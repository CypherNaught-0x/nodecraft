#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

//! NodeCraft providers: the Provider trait and adapters to model services.
//!
//! Layer and allowed dependencies: `docs/architecture.md`, enforced by `cargo xtask layers`.
//!
//! - [`Provider`]: submit / poll / cancel, implemented by one module per service behind a Cargo
//!   feature each (CONTRIBUTING.md, "Adding a model or provider").
//! - [`ProviderError`] with the shared [`ErrorKind`]s, which say whether to retry.
//! - [`Http`]: the transport, with [`ReqwestHttp`] (feature `http`) for desktop and browser.
//! - [`run_to_completion`] / [`resume`] / [`fetch_output`]: the submit → poll → download loop
//!   queue-style APIs share.
//!
//! `exec` (same layer) can't depend on this crate or the other way round: the engine connects
//! them by implementing `exec::driver::JobRunner` with [`run_to_completion`], wrapping exec's
//! `CancelToken` as a [`CancelSignal`] and the app's runtime as a [`Clock`]. A failed run that
//! carries a handle ([`RunFailure::handle`]) must be resumed, never resubmitted.

/// AWS credentials and SigV4 signing (#1163), for Bedrock.
#[cfg(feature = "llm")]
pub mod aws;
pub mod base_url;
#[cfg(feature = "bfl")]
pub mod bfl;
#[cfg(any(feature = "bfl", feature = "kling", feature = "llm", feature = "meshy", feature = "tripo"))]
#[allow(dead_code)]
mod billed;
pub mod broker;
#[cfg(feature = "comfy-cloud")]
pub mod comfy_cloud;
#[cfg(feature = "comfyui")]
pub mod comfyui;
// Each adapter uses the parts its provider needs.
#[cfg(any(
    feature = "bfl",
    feature = "comfy-cloud",
    feature = "deepgram",
    feature = "elevenlabs",
    feature = "fal",
    feature = "gemini-images",
    feature = "gemini-llm",
    feature = "gemini-video",
    feature = "google-cloud",
    feature = "higgsfield",
    feature = "kling",
    feature = "litellm-images",
    feature = "magnific",
    feature = "meshy",
    feature = "openai-audio",
    feature = "openai-images",
    feature = "replicate",
    feature = "runway",
    feature = "seedance",
    feature = "seedream",
    feature = "stability",
    feature = "tripo",
))]
#[allow(dead_code)]
mod common;
#[cfg(feature = "deepgram")]
pub mod deepgram;
mod delivery;
#[cfg(feature = "elevenlabs")]
pub mod elevenlabs;
mod error;
#[cfg(feature = "fal")]
pub mod fal;
/// The Gemini API's error table, shared by its image and video adapters.
#[cfg(any(feature = "gemini-images", feature = "gemini-video"))]
mod gemini_error;
#[cfg(feature = "gemini-images")]
pub mod gemini_images;
#[cfg(feature = "gemini-llm")]
pub mod gemini_llm;
#[cfg(feature = "gemini-video")]
pub mod gemini_video;
#[cfg(feature = "google-cloud")]
pub mod google_cloud;
#[cfg(feature = "higgsfield")]
pub mod higgsfield;
pub mod http;
#[cfg(feature = "huggingface")]
pub mod huggingface;
#[cfg(feature = "kling")]
pub mod kling;
#[cfg(feature = "litellm-images")]
pub mod litellm_images;
#[cfg(feature = "llm")]
pub mod llm;
#[cfg(feature = "magnific")]
pub mod magnific;
#[cfg(feature = "meshy")]
pub mod meshy;
/// Deterministic testing tools, available locally in unit tests or with feature `testkit`.
#[cfg(any(test, feature = "testkit"))]
pub mod mock;
#[cfg(any(feature = "tripo", feature = "meshy", feature = "higgsfield", feature = "seedance", feature = "kling"))]
mod model_file;
/// ModelArk's error table, shared by its image and video adapters.
#[cfg(any(feature = "seedance", feature = "seedream"))]
mod modelark;
pub mod moved;
#[cfg(feature = "openai-audio")]
pub mod openai_audio;
/// OpenAI's error table, shared by its audio and image adapters and LiteLLM's image adapter.
#[cfg(any(feature = "litellm-images", feature = "openai-audio", feature = "openai-images"))]
#[allow(dead_code)]
mod openai_error;
#[cfg(feature = "openai-images")]
pub mod openai_images;
#[cfg(any(feature = "comfyui", feature = "comfy-cloud"))]
mod oversize;
mod provider;
// Each adapter uses the parts its provider's replies need.
#[cfg(any(
    feature = "bfl",
    feature = "comfy-cloud",
    feature = "deepgram",
    feature = "elevenlabs",
    feature = "fal",
    feature = "gemini-images",
    feature = "gemini-llm",
    feature = "gemini-video",
    feature = "google-cloud",
    feature = "higgsfield",
    feature = "kling",
    feature = "litellm-images",
    feature = "magnific",
    feature = "meshy",
    feature = "openai-audio",
    feature = "openai-images",
    feature = "replicate",
    feature = "runway",
    feature = "seedance",
    feature = "seedream",
    feature = "stability",
    feature = "tripo",
))]
#[allow(dead_code)]
mod reason;
#[cfg(feature = "replicate")]
pub mod replicate;
#[cfg(feature = "llm")]
mod rig_http;
#[cfg(feature = "runway")]
pub mod runway;
pub mod secrets;
#[cfg(feature = "seedance")]
pub mod seedance;
#[cfg(feature = "seedream")]
pub mod seedream;
#[cfg(feature = "stability")]
pub mod stability;
mod task;
// Which of its parts are used depends on the features and the platform.
#[cfg(all(not(target_arch = "wasm32"), any(feature = "comfyui", feature = "openai-audio")))]
#[allow(dead_code)]
mod tls;
#[cfg(feature = "tripo")]
pub mod tripo;

pub use delivery::{HttpFailure, MAX_STREAMED_TEXT, MAX_TEXT_DELTA, RequestContext, SubmitContext};
pub use error::{CONTEXT_LIMIT, CONTEXT_LIMIT_FIX, ErrorKind, ProviderError, is_context_limit_text};
#[cfg(feature = "http")]
pub use http::ReqwestHttp;
pub use http::{ChunkSink, Http, HttpMethod, HttpRequest, HttpResponse, MAX_REDIRECTS, USER_AGENT};
pub use provider::{
    BoxFuture, CancelSignal, Clock, Completed, JobHandle, JobInput, JobProgress, MAX_STAGED_BODY, MaybeSendSync, Output, Provider, ProviderJob, StagedSubmit,
    Stager, Submission, Usage,
};
pub use task::{
    DEFAULT_JOB_DEADLINE_MS, DEFAULT_QUEUE_DEADLINE_MS, Downloaded, RunFailure, RunLimits, RunUpdate, check_media, fetch_output, replay, resume,
    run_to_completion, run_to_completion_staged,
};

#[cfg(test)]
#[cfg(all(
    feature = "bfl",
    feature = "comfy-cloud",
    feature = "deepgram",
    feature = "elevenlabs",
    feature = "fal",
    feature = "gemini-images",
    feature = "gemini-video",
    feature = "google-gemini-images",
    feature = "google-tts",
    feature = "google-veo",
    feature = "higgsfield",
    feature = "kling",
    feature = "litellm-images",
    feature = "magnific",
    feature = "meshy",
    feature = "openai-audio",
    feature = "openai-images",
    feature = "replicate",
    feature = "runway",
    feature = "seedance",
    feature = "seedream",
    feature = "stability",
    feature = "tripo",
))]
mod conformance_tests;

#[cfg(test)]
#[path = "mock/tests.rs"]
mod mock_tests;
