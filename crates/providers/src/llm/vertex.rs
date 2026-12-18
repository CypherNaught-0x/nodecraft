//! Gemini chat on Google Cloud Vertex AI (#1151): where requests go, and the credential.
//!
//! Requests go to `https://{location}-aiplatform.googleapis.com/v1beta1/projects/{project}/
//! locations/{location}/publishers/google/models/{model}:generateContent` (or
//! `:streamGenerateContent?alt=sse`); the `global` location is served from
//! `aiplatform.googleapis.com`, with no region before it. The project is the service account's
//! own; the location is a setting, `global` unless the person picks a region. They are signed in
//! as the Google Cloud service account Veo, Cloud TTS and the Gemini image models already use
//! (keychain account [`crate::google_cloud::ACCOUNT`]): its key signs a token request, and the
//! hour-long access token goes as `Authorization: Bearer`. Express-mode API keys aren't taken
//! (docs/decisions/2026-12-18-vertex-chat.md).

use super::{Dialect, Endpoint};
use crate::provider::{BoxFuture, MaybeSendSync};
use crate::{ErrorKind, ProviderError};

/// The provider id, scheduler lane and catalog prefix of Gemini chat on Vertex AI.
pub const GOOGLE_GEMINI_LLM: &str = "google-gemini-llm";
/// The location used when none is set: Google's global endpoint, which serves the most models
/// and spreads load across regions.
pub const VERTEX_DEFAULT_LOCATION: &str = "global";
/// Longest location code accepted (`northamerica-northeast1` is 23).
const MAX_LOCATION: usize = 32;

/// Mints the short-lived bearer token a request carries: a Google Cloud service account's.
pub(crate) trait TokenSource: MaybeSendSync {
    /// A token for `Authorization: Bearer`, fetched or held.
    fn bearer(&self) -> BoxFuture<'_, Result<String, ProviderError>>;
    /// Drops the held token, after the API refused it.
    fn forget(&self);
}

#[cfg(feature = "google-gemini-llm")]
impl TokenSource for crate::google_cloud::Tokens {
    fn bearer(&self) -> BoxFuture<'_, Result<String, ProviderError>> {
        Box::pin(crate::google_cloud::Tokens::bearer(self))
    }
    fn forget(&self) {
        crate::google_cloud::Tokens::forget(self);
    }
}

/// Shared by settings readiness and the endpoint. A location is `global` or a region code such
/// as `us-central1` or `europe-west4`: lowercase words joined by hyphens, the last ending in its
/// number. The multi-regions (`us`, `eu`) are served from other hosts and aren't taken. Errors
/// never echo the supplied value.
pub fn validate_vertex_location(location: &str) -> Result<(), ProviderError> {
    let bad = || {
        ProviderError::new(
            ErrorKind::UnsupportedInput,
            "set google_cloud_location to global, or to a Google Cloud region that serves the model, such as northamerica-northeast1",
        )
    };
    if location == VERTEX_DEFAULT_LOCATION {
        return Ok(());
    }
    if location.is_empty() || location.len() > MAX_LOCATION {
        return Err(bad());
    }
    let parts: Vec<&str> = location.split('-').collect();
    let Some((last, words)) = parts.split_last() else { return Err(bad()) };
    let letters = last.trim_end_matches(|c: char| c.is_ascii_digit());
    let digits = last.len().saturating_sub(letters.len());
    let word = |w: &str| !w.is_empty() && w.bytes().all(|c| c.is_ascii_lowercase());
    if words.is_empty() || !words.iter().all(|w| word(w)) || !word(letters) || !(1..=2).contains(&digits) {
        return Err(bad());
    }
    Ok(())
}

/// The host serving `location`, checked.
fn host(location: &str) -> Result<String, ProviderError> {
    validate_vertex_location(location)?;
    Ok(if location == VERTEX_DEFAULT_LOCATION { "aiplatform.googleapis.com".to_owned() } else { format!("{location}-aiplatform.googleapis.com") })
}

impl Endpoint {
    /// Gemini chat on Vertex AI in `project` and `location` (#1151). The request's model is a
    /// Gemini model id such as `gemini-3.8-flash`, sent in the path. It carries no key: the
    /// client signs in with a service account ([`super::LlmClient::vertex`]).
    pub fn vertex(project: &str, location: &str) -> Result<Self, ProviderError> {
        let location = location.trim();
        let host = host(location)?;
        // Project ids are lowercase letters, digits and hyphens; the service account's is checked
        // when it is stored, and a caller's here.
        if project.is_empty() || project.len() > 63 || !project.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
            return Err(ProviderError::new(ErrorKind::UnsupportedInput, "a Google Cloud project id is lowercase letters, digits and hyphens"));
        }
        Ok(Self {
            id: GOOGLE_GEMINI_LLM.into(),
            dialect: Dialect::Gemini,
            base_url: format!("https://{host}/v1beta1/projects/{project}/locations/{location}/publishers/google/models"),
            key: None,
        })
    }
}

#[cfg(feature = "google-gemini-llm")]
impl super::LlmClient {
    /// Gemini chat on Vertex AI in `location`, in the project of the service account stored as
    /// `secret` (see [`crate::google_cloud::compact`]). Building it reads the account and sends
    /// nothing; the first request asks Google for a token, kept for its hour.
    pub fn vertex(
        secret: &crate::secrets::Secret,
        location: &str,
        http: std::sync::Arc<dyn crate::Http>,
        clock: crate::google_cloud::Clock,
    ) -> Result<Self, ProviderError> {
        let account = crate::google_cloud::ServiceAccount::from_secret(secret)?;
        let endpoint = Endpoint::vertex(account.project(), location)?;
        let tokens = crate::google_cloud::Tokens::new(account, std::sync::Arc::clone(&http), clock);
        Ok(Self::new(endpoint, http).with_tokens(std::sync::Arc::new(tokens)))
    }
}
