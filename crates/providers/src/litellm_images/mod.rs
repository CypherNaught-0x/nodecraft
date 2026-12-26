//! Image generation through a LiteLLM proxy: `POST {proxy}/v1/images/generations`, in OpenAI's
//! format, for whatever image model the proxy serves
//! (<https://docs.litellm.ai/docs/image_generation>, read 2026-12-25).
//!
//! - **Which model.** The proxy's own model name is sent as it is listed. The proxy decides which
//!   service makes the image, so nothing here is specific to one: size and quality are sent only
//!   when the person chose them, since many models refuse settings they don't know.
//! - **What comes back.** `b64_json` or a link, whichever the model's service gives. A
//!   link is fetched here, without the key and without following redirects, since links expire and
//!   the image is paid for. Bytes are checked before they are a result. Of several images, those that
//!   arrived are kept when another can't be had.
//! - **What it costs.** The proxy's `x-litellm-response-cost` header, when it sends one.
//! - **One request.** The API has no idempotency key, no job to poll and no cancel, so a lost
//!   reply is final: it is never sent again by itself.
use crate::base_url::ServerUrl;
use crate::secrets::Secret;
use crate::{
    BoxFuture, Completed, ErrorKind, Http, HttpMethod, HttpRequest, HttpResponse, JobHandle, JobInput, JobProgress, Output, Provider, ProviderError,
    ProviderJob, Submission, SubmitContext, Usage,
};
use base64::Engine as _;
use serde_json::{Map, Value, json};
use std::sync::Arc;

#[cfg(test)]
mod tests;

pub const ID: &str = "litellm-images";
/// Sizes offered; `auto` leaves the choice to the model and isn't sent.
pub const SIZES: [&str; 4] = ["auto", "1024x1024", "1536x1024", "1024x1536"];
/// Qualities offered; `auto` isn't sent.
pub const QUALITIES: [&str; 4] = ["auto", "low", "medium", "high"];
pub const MAX_IMAGES: u64 = 10;

const MIB: usize = 1024 * 1024;
const MAX_PROMPT_BYTES: usize = 128_000;
const MAX_MODEL_BYTES: usize = 256;
const MAX_REPLY_BYTES: usize = 65 * MIB;
const MAX_IMAGE_BYTES: usize = 32 * MIB;
const MAX_LINK_BYTES: usize = 16 * 1024;
const TIMEOUT_MS: u64 = 600_000;
const DOWNLOAD_TIMEOUT_MS: u64 = 120_000;
/// Fetching a finished image is free, so a lost one is asked for again.
const DOWNLOAD_TRIES: usize = 2;
const LIMITS: nodecraft_media::Limits =
    nodecraft_media::Limits { max_input_bytes: MAX_IMAGE_BYTES as u64, max_width: 8192, max_height: 8192, max_alloc: 256 * MIB as u64 };

fn invalid(message: &'static str) -> ProviderError {
    ProviderError::new(ErrorKind::UnsupportedInput, message)
}

fn malformed(message: &'static str) -> ProviderError {
    ProviderError::new(ErrorKind::Malformed, message)
}

pub struct LiteLlmImages {
    /// The proxy's root, without `/v1`.
    server: ServerUrl,
    key: Option<Secret>,
    http: Arc<dyn Http>,
}

impl LiteLlmImages {
    /// `key` is the proxy's virtual key; a proxy may run without one. Refused when the key would
    /// cross a network unencrypted.
    pub fn new(server: ServerUrl, key: Option<Secret>, http: Arc<dyn Http>) -> Result<Self, ProviderError> {
        if key.is_some() && !server.may_send_key() {
            return Err(invalid(crate::base_url::INVALID_BASE_URL));
        }
        Ok(Self { server, key, http })
    }

    fn request(&self, job: &ProviderJob) -> Result<(HttpRequest, usize), ProviderError> {
        let (body, count) = body(job)?;
        let request = HttpRequest { method: HttpMethod::Post, body, ..HttpRequest::get(self.server.join("v1/images/generations")) }
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .timeout_ms(TIMEOUT_MS)
            .max_response_bytes(MAX_REPLY_BYTES);
        let request = match &self.key {
            Some(key) => request.secret_header("Authorization", format!("Bearer {}", key.expose())),
            None => request,
        };
        Ok((request, count))
    }

    async fn perform(&self, job: &ProviderJob, context: Option<&SubmitContext>) -> Result<Completed, ProviderError> {
        let (request, count) = self.request(job)?;
        // One request, never replayed: from here a lost reply may hide billed images.
        if let Some(context) = context {
            context.paid();
        }
        let reply = self.http.send_no_redirect(request).await.map_err(|error| {
            let what = "the images may have been made and billed";
            crate::reason::lost(error, "the LiteLLM server", what)
        })?;
        if reply.is_success() {
            let (images, usage) = parse(&reply, count)?;
            let (mut outputs, mut problem) = (Vec::new(), None);
            for image in images {
                let image = match image {
                    Ok(Image::Here(output)) => Ok(output),
                    Ok(Image::Link(url)) => self.fetched(&url).await,
                    Err(error) => Err(error),
                };
                match image {
                    Ok(output) => outputs.push(output),
                    Err(error) => problem = problem.or(Some(error)),
                }
            }
            return match problem {
                Some(problem) if outputs.is_empty() => Err(problem),
                _ => Ok(Completed { usage, ..Completed::new(outputs) }),
            };
        }
        let refusal = refusal(&reply);
        if refusal.is_some()
            && let Some(context) = context
        {
            context.refused();
        }
        let (kind, what) = refusal.unwrap_or_else(|| status(reply.status));
        let mut error = ProviderError::new(kind, crate::reason::because(what, &self.why(&reply)));
        error.retry_after_ms = crate::common::retry_after(&reply);
        Err(crate::common::uncertain(error, refusal.is_some()))
    }

    /// The image a link in the reply leads to. The request carries no key: files are often kept by
    /// another service.
    async fn fetched(&self, url: &str) -> Result<Output, ProviderError> {
        // Without its query, which may be a signature.
        let bare = url.split(['?', '#']).next().unwrap_or(url);
        let host = ServerUrl::parse(bare).ok().filter(ServerUrl::may_send_key);
        // Only a server on this machine or network may name files there: one elsewhere could have
        // NodeCraft ask the person's own devices.
        let elsewhere = host.is_some_and(|host| !host.is_local() || self.server.is_local());
        if url.len() > MAX_LINK_BYTES || !(elsewhere || same_origin(bare, &self.server.join(""))) {
            return Err(malformed("the image was made and billed, but the reply's link to it can't be used"));
        }
        let mut tries = 1;
        loop {
            let request = HttpRequest::get(url).timeout_ms(DOWNLOAD_TIMEOUT_MS).max_response_bytes(MAX_IMAGE_BYTES);
            // Never the error's own words, which could quote the link.
            let lost = |error: ProviderError| ProviderError::new(error.kind, "the image was made and billed, but its download from the reply's link failed");
            let failed = |status| format!("the image was made and billed, but its download from the reply's link was refused (HTTP {status})");
            match crate::common::download(self.http.as_ref(), request, lost, failed).await {
                Ok(reply) => return checked(reply.body),
                Err(error) if tries >= DOWNLOAD_TRIES => return Err(error),
                Err(_) => tries += 1,
            }
        }
    }

    /// The server's own words about a failed request, safe to show.
    fn why(&self, reply: &HttpResponse) -> String {
        let body = crate::reason::json(&reply.body);
        let message = body.as_ref().and_then(|body| body.get("error")).and_then(|error| crate::reason::text(error, &["message"])).unwrap_or_default();
        crate::reason::said(message, |text| self.key.as_ref().is_some_and(|key| crate::reason::repeats(text, key.expose())))
    }
}

/// The request body, and how many images it asks for.
fn body(job: &ProviderJob) -> Result<(Vec<u8>, usize), ProviderError> {
    if job.model.is_empty() || job.model.len() > MAX_MODEL_BYTES {
        return Err(invalid("the LiteLLM model name is empty or too long"));
    }
    let mut prompt = None;
    for input in &job.inputs {
        match input {
            JobInput::Text { role, text } if role == "prompt" && prompt.is_none() => prompt = Some(text.as_str()),
            _ => return Err(invalid("images through LiteLLM are made from one prompt")),
        }
    }
    let prompt = prompt.filter(|text| !text.trim().is_empty()).ok_or_else(|| invalid("the image needs a prompt"))?;
    if prompt.len() > MAX_PROMPT_BYTES {
        return Err(invalid("the image prompt is too long"));
    }
    let mut body = Map::from_iter([("model".to_owned(), json!(job.model)), ("prompt".to_owned(), json!(prompt))]);
    let mut count = 1;
    for (name, value) in &job.params {
        let choices: &[&str] = match name.as_str() {
            "size" => &SIZES,
            "quality" => &QUALITIES,
            "n" => {
                count = value.as_u64().filter(|n| (1..=MAX_IMAGES).contains(n)).ok_or_else(|| invalid("the image count must be between 1 and 10"))?;
                // One is every model's default, and some take nothing else.
                if count > 1 {
                    body.insert(name.clone(), json!(count));
                }
                continue;
            }
            _ => return Err(invalid("unknown image setting")),
        };
        let chosen = crate::common::choice_or(Some(value), "auto", choices).map_err(|_| invalid("that image setting isn't one offered for LiteLLM"))?;
        if chosen != "auto" {
            body.insert(name.clone(), json!(chosen));
        }
    }
    let body = serde_json::to_vec(&Value::Object(body)).map_err(|_| invalid("the image request couldn't be written"))?;
    Ok((body, usize::try_from(count).unwrap_or(1)))
}

/// A refusal the proxy or OpenAI documents, where nothing was made.
fn refusal(reply: &HttpResponse) -> Option<(ErrorKind, &'static str)> {
    let error = crate::reason::json(&reply.body).and_then(|body| body.get("error").cloned());
    // The proxy's own budget check comes before it calls any model.
    if matches!(reply.status, 400 | 429) && error.as_ref().and_then(|error| error.get("type")).and_then(Value::as_str) == Some("budget_exceeded") {
        return Some((ErrorKind::Budget, "the LiteLLM key's budget is used up"));
    }
    crate::openai_error::refusal_kind(reply).map(|kind| match kind {
        ErrorKind::Auth => (kind, "the LiteLLM server refused the key, or the key may not use this model"),
        ErrorKind::Budget => (kind, "a spending limit prevents this request"),
        ErrorKind::RateLimited => (kind, "the LiteLLM server is rate limited"),
        _ => (kind, "the LiteLLM server refused the image request"),
    })
}

fn status(status: u16) -> (ErrorKind, &'static str) {
    match status {
        300..=399 => (ErrorKind::Malformed, "the LiteLLM server answered with a redirect, which isn't followed; use its final address"),
        400 | 413 | 415 | 422 => (ErrorKind::UnsupportedInput, "the LiteLLM server refused the image request"),
        401 | 403 => (ErrorKind::Auth, "the LiteLLM server refused the key, or the key may not use this model"),
        402 => (ErrorKind::Budget, "a spending limit prevents this request"),
        404 | 405 | 410 => (ErrorKind::NotFound, "the LiteLLM server doesn't have this image model, or no image API at this address"),
        408 | 504 => (ErrorKind::Timeout, "the image request timed out"),
        429 => (ErrorKind::RateLimited, "the LiteLLM server is rate limited"),
        503 => (ErrorKind::Busy, "the LiteLLM server or the model behind it is overloaded"),
        _ => (ErrorKind::Server, "the LiteLLM server couldn't make the image"),
    }
}

/// Whether two addresses are one server's: what the person chose to talk to may keep its files there,
/// however it is reached. An address with a name or password in it is none.
fn same_origin(link: &str, server: &str) -> bool {
    let (Ok(link), Ok(server)) = (url::Url::parse(link), url::Url::parse(server)) else { return false };
    link.username().is_empty() && link.password().is_none() && link.origin().is_tuple() && link.origin() == server.origin()
}

/// An image as the reply gives it.
enum Image {
    Here(Output),
    Link(String),
}

type Images = Vec<Result<Image, ProviderError>>;

fn parse(reply: &HttpResponse, count: usize) -> Result<(Images, Usage), ProviderError> {
    if reply.body.len() > MAX_REPLY_BYTES {
        return Err(malformed("the image reply is larger than NodeCraft reads"));
    }
    let body: Value = serde_json::from_slice(&reply.body).map_err(|_| malformed("the LiteLLM server's image reply isn't JSON"))?;
    let data = body.get("data").and_then(Value::as_array).filter(|data| !data.is_empty()).ok_or_else(|| malformed("the reply holds no image"))?;
    if data.len() > count {
        return Err(malformed("the reply holds more images than were asked for"));
    }
    let images = data.iter().map(|image| {
        let text = |name: &str| image.get(name).and_then(Value::as_str).filter(|text| !text.is_empty());
        match (text("b64_json"), text("url")) {
            (Some(encoded), _) => decoded(encoded).map(Image::Here),
            // Some services put the whole image in the link.
            (None, Some(url)) => match url.strip_prefix("data:image/").and_then(|rest| rest.split_once(";base64,")) {
                Some((_, encoded)) => decoded(encoded).map(Image::Here),
                None => Ok(Image::Link(url.to_owned())),
            },
            (None, None) => Err(malformed("an image in the reply is empty")),
        }
    });
    let tokens = |name: &str| body.get("usage").and_then(|usage| usage.get(name)).and_then(Value::as_u64);
    let usage = Usage {
        input_tokens: tokens("input_tokens"),
        output_tokens: tokens("output_tokens"),
        cost: crate::llm::reported_cost(&reply.headers),
        ..Usage::default()
    };
    Ok((images.collect(), usage))
}

fn decoded(encoded: &str) -> Result<Output, ProviderError> {
    // Three bytes for each four characters.
    if encoded.len() / 4 > MAX_IMAGE_BYTES / 3 {
        return Err(malformed("an image in the reply is larger than NodeCraft reads"));
    }
    checked(base64::engine::general_purpose::STANDARD.decode(encoded).map_err(|_| malformed("an image in the reply couldn't be decoded"))?)
}

fn checked(bytes: Vec<u8>) -> Result<Output, ProviderError> {
    let meta = nodecraft_media::probe_image(&bytes, &LIMITS).map_err(|_| malformed("an image in the reply is damaged or of a kind NodeCraft can't read"))?;
    Ok(Output::Bytes { mime: meta.mime.to_owned(), bytes: Arc::from(bytes) })
}

impl Provider for LiteLlmImages {
    fn id(&self) -> &str {
        ID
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
        Box::pin(async { Err(ProviderError::new(ErrorKind::NotFound, "images through LiteLLM finish at submit; there is no job to poll")) })
    }
    fn cancel<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async { Err(invalid("a sent image request can't be cancelled")) })
    }
}
