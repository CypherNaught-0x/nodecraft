//! What every adapter promises, whatever its provider's wire format (docs/providers.md "What every
//! adapter does"):
//!
//! - a documented refusal of the paid request releases its charge, tells the person what to change,
//!   and keeps the wait a rate limit asked for; anything else stays possibly billed;
//! - the provider's own words reach the person, and the key or a signed link never does;
//! - a finished result whose file can't be fetched yet is fetched again, never given up or bought
//!   again, and without the key;
//! - cancelling a job that has already finished keeps its result.
//!
//! A new adapter gets a row in [`cases`]. What is particular to one is tested in its own module.
use crate::secrets::Secret;
use crate::{
    BoxFuture, CancelSignal, Clock, ErrorKind, Http, HttpMethod, HttpRequest, HttpResponse, JobHandle, JobInput, Output, Provider, ProviderError, ProviderJob,
    RunLimits, Submission, SubmitContext,
};
use futures::executor::block_on;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const KEY: &str = "conformance-fixture-key-not-real";
const GLB: &[u8] = include_bytes!("fal/fixtures/triangle.glb");
const MP4: &[u8] = include_bytes!("fal/fixtures/blue.mp4");
const WAV: &[u8] = include_bytes!("fal/fixtures/tone.wav");

/// Replies in order, and what was asked for each.
#[derive(Default)]
struct Script {
    replies: Mutex<VecDeque<HttpResponse>>,
    sent: Mutex<Vec<HttpRequest>>,
}
impl Script {
    fn new(replies: impl IntoIterator<Item = HttpResponse>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into_iter().collect()), sent: Mutex::default() })
    }
    fn next(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        let url = request.url.clone();
        self.sent.lock().unwrap().push(request);
        let reply = self.replies.lock().unwrap().pop_front().unwrap_or_else(|| panic!("no reply is left for {url}"));
        Box::pin(async { Ok(reply) })
    }
    fn is_done(&self) -> bool {
        self.replies.lock().unwrap().is_empty()
    }
    fn sent(&self) -> Vec<HttpRequest> {
        self.sent.lock().unwrap().clone()
    }
}
impl Http for Script {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        assert_eq!(request.method, HttpMethod::Get, "a paid create never follows redirects");
        self.next(request)
    }
    fn send_no_redirect(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        self.next(request)
    }
}
/// Cancelled from the start.
struct Cancelled;
impl CancelSignal for Cancelled {
    fn is_cancelled(&self) -> bool {
        true
    }
    fn cancelled(&self) -> BoxFuture<'_, ()> {
        Box::pin(std::future::ready(()))
    }
}
struct Never;
impl CancelSignal for Never {
    fn is_cancelled(&self) -> bool {
        false
    }
    fn cancelled(&self) -> BoxFuture<'_, ()> {
        Box::pin(std::future::pending())
    }
}
/// Virtual time: sleeping advances it.
#[derive(Default)]
struct Waited(AtomicU64);
impl Clock for Waited {
    fn sleep(&self, ms: u64) -> BoxFuture<'static, ()> {
        self.0.fetch_add(ms, Ordering::SeqCst);
        Box::pin(async {})
    }
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

type Build = fn(Arc<dyn Http>) -> Arc<dyn Provider>;
struct Case {
    name: &'static str,
    build: Build,
    job: ProviderJob,
    /// Replies to what goes before the paid create: a token, a catalog, an upload.
    before: Vec<HttpResponse>,
    /// Documented refusals of a create: the status, the body with `{}` where its message goes,
    /// and the kind of error it is.
    refusals: Vec<(u16, Value, ErrorKind)>,
    /// For a provider whose jobs are polled.
    queue: Option<Queue>,
}
struct Queue {
    created: Value,
    /// What a poll of the finished job reads, before its file.
    finished: Vec<HttpResponse>,
    /// The file itself, or `None` when it comes inside the poll's reply.
    file: Option<Vec<u8>>,
    /// Replies to a cancel sent after the job finished. None when the adapter sends nothing.
    cancel: Vec<HttpResponse>,
}

fn key() -> Secret {
    Secret::new(KEY).unwrap()
}
fn ok(body: Value) -> HttpResponse {
    HttpResponse { status: 200, headers: vec![], body: serde_json::to_vec(&body).unwrap() }
}
fn file(bytes: &[u8]) -> HttpResponse {
    HttpResponse { status: 200, headers: vec![], body: bytes.to_vec() }
}
fn png(width: u32, height: u32) -> Vec<u8> {
    let bytes = usize::try_from(width * height * 4).unwrap();
    nodecraft_media::encode_png(width, height, &vec![120; bytes], &Default::default()).unwrap()
}
/// A Google Cloud account's token, which stands in for the key in what must not be shown.
fn token() -> HttpResponse {
    ok(json!({"access_token": KEY, "expires_in": 3599, "token_type": "Bearer"}))
}
fn google_clock() -> crate::google_cloud::Clock {
    Arc::new(|| Some(1_790_000_000))
}

/// `body` with `message` in its place, as sent.
fn fill(body: &Value, message: &str) -> Vec<u8> {
    serde_json::to_string(body).unwrap().replace("{}", message).into_bytes()
}

fn job(model: &str, params: Value) -> ProviderJob {
    ProviderJob {
        model: model.into(),
        params: params.as_object().unwrap().clone(),
        inputs: vec![JobInput::Text { role: "prompt".into(), text: "A paper boat".into() }],
        idempotency_key: "nodecraft:r:1".into(),
    }
}
const UUID: &str = "17f20503-6c24-4c16-946b-35dbbce2af2f";
fn runway_done() -> HttpResponse {
    ok(json!({"id": UUID, "status": "SUCCEEDED", "output": ["https://dnznrvs05pmza.cloudfront.net/a.mp4?_jwt=x"], "cost": {"credits": 60}}))
}
fn seedance_done() -> HttpResponse {
    let link = "https://ark-content-generation-ap-southeast-1.tos-ap-southeast-1.bytepluses.com/a.mp4?X-Tos-Signature=x";
    ok(json!({"id": "cgt-1", "model": crate::seedance::V2_0, "status": "succeeded", "content": {"video_url": link}, "duration": 5}))
}
fn prediction(status: &str, output: Value) -> Value {
    let (model, version) = crate::replicate::SDXL.split_once(':').unwrap();
    json!({"id": "p1", "model": model, "version": version, "status": status, "data_removed": false, "output": output})
}
fn encode(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}
fn recording(model: &str) -> ProviderJob {
    let inputs = vec![JobInput::Media { role: "audio".into(), mime: "audio/wav".into(), bytes: Arc::from(WAV) }];
    ProviderJob { inputs, ..job(model, json!({})) }
}
fn cases() -> Vec<Case> {
    use ErrorKind::{Auth, Budget, RateLimited, UnsupportedInput};
    let mut upscale = job(crate::magnific::PRECISION_V2, json!({}));
    upscale.inputs = vec![JobInput::Media { role: "image".into(), mime: "image/png".into(), bytes: png(2, 3).into() }];
    let fal = "https://queue.fal.run/fal-ai/flux/requests/r_1";
    let veo = format!("projects/nodecraft-test/locations/us-central1/publishers/google/models/{}/operations/{UUID}", crate::google_cloud::veo::FAST);
    let google = |status: &str| json!({"error": {"code": 0, "status": status, "message": "{}"}});
    let openai = |code: &str, kind: &str| json!({"error": {"code": code, "type": kind, "message": "{}"}});
    let listed = || json!({"detail": [{"loc": ["body", "prompt"], "msg": "{}", "type": "value_error"}]});
    vec![
        Case {
            name: "bfl",
            build: |http| Arc::new(crate::bfl::Bfl::new(key(), http)),
            job: job(crate::bfl::MODEL, json!({"width": 64, "height": 64})),
            before: vec![],
            refusals: vec![
                (422, listed(), UnsupportedInput),
                (402, json!({"detail": "{}"}), Budget),
                (429, json!({"detail": "{}"}), RateLimited),
                (403, json!({"detail": "{}"}), Auth),
            ],
            queue: Some(Queue {
                created: json!({"id": "task_1", "polling_url": "https://api.eu1.bfl.ai/v1/get_result?id=task_1", "cost": 1.4}),
                finished: vec![ok(
                    json!({"id": "task_1", "status": "Ready", "result": {"sample": "https://delivery.eu1.bfl.ai/a.png?signature=x"}, "cost": 1.4}),
                )],
                file: Some(png(64, 64)),
                cancel: vec![],
            }),
        },
        Case {
            name: "runway",
            build: |http| Arc::new(crate::runway::Runway::new(key(), http)),
            job: job(crate::runway::GEN4_5, json!({})),
            before: vec![],
            refusals: vec![
                (400, json!({"error": "Validation of body failed", "issues": [{"code": "custom", "path": ["promptText"], "message": "{}"}]}), UnsupportedInput),
                (429, json!({"error": "{}"}), RateLimited),
            ],
            queue: Some(Queue {
                created: json!({"id": UUID, "estimatedCost": {"credits": 60}}),
                finished: vec![runway_done()],
                file: Some(MP4.to_vec()),
                // It reads the task and deletes nothing: deleting a finished task erases its video.
                cancel: vec![runway_done()],
            }),
        },
        Case {
            name: "meshy",
            build: |http| Arc::new(crate::meshy::Meshy::new(key(), http)),
            job: job(crate::meshy::TEXT, json!({})),
            before: vec![],
            refusals: vec![
                (400, json!({"message": "{}"}), UnsupportedInput),
                (402, json!({"message": "{}"}), Budget),
                (429, json!({"message": "{}"}), RateLimited),
            ],
            queue: Some(Queue {
                created: json!({"result": UUID}),
                finished: vec![ok(json!({"id": UUID, "status": "SUCCEEDED", "model_urls": {"glb": "https://assets.meshy.ai/model.glb?Signature=x"}}))],
                file: Some(GLB.to_vec()),
                cancel: vec![],
            }),
        },
        Case {
            name: "seedream",
            build: |http| Arc::new(crate::seedream::Seedream::new(key(), http)),
            job: job(crate::seedream::MODEL, json!({})),
            before: vec![],
            refusals: vec![
                (400, json!({"error": {"code": "InvalidParameter", "message": "{}", "param": "size", "type": "BadRequest"}}), UnsupportedInput),
                (429, json!({"error": {"code": "ModelAccountRpmRateLimitExceeded", "message": "{}"}}), RateLimited),
            ],
            queue: None,
        },
        Case {
            name: "gemini-video",
            build: |http| Arc::new(crate::gemini_video::GeminiVideo::new(key(), http)),
            job: job(crate::gemini_video::OMNI_FLASH, json!({})),
            before: vec![],
            refusals: vec![
                (400, json!({"error": {"code": "invalid_request", "message": "{}"}}), UnsupportedInput),
                (429, json!({"error": {"code": "rate_limit_exceeded", "message": "{}"}}), RateLimited),
            ],
            queue: Some(Queue {
                created: json!({"id": "v1_abc", "status": "completed", "steps": [{"type": "model_output", "content": [{"type": "video", "mime_type": "video/mp4", "uri": "files/a1b2c3"}]}]}),
                finished: vec![ok(json!({"name": "files/a1b2c3", "state": "ACTIVE"}))],
                file: Some(MP4.to_vec()),
                cancel: vec![],
            }),
        },
        Case {
            name: "fal",
            build: |http| Arc::new(crate::fal::Fal::new(key(), http)),
            job: job(crate::fal::FLUX, json!({})),
            before: vec![],
            refusals: vec![
                (401, json!({"detail": "{}"}), Auth),
                (403, json!({"detail": "User is locked. Reason: Exhausted balance. {}"}), Budget),
                (429, json!({"detail": "{}"}), RateLimited),
            ],
            queue: Some(Queue {
                created: json!({"request_id": "r_1", "status": "IN_QUEUE", "status_url": format!("{fal}/status"), "response_url": fal, "cancel_url": format!("{fal}/cancel")}),
                finished: vec![ok(json!({"status": "COMPLETED"})), ok(json!({"images": [{"url": "https://fal.media/fixture", "width": 2, "height": 2}]}))],
                file: Some(png(2, 2)),
                cancel: vec![HttpResponse { status: 400, ..ok(json!({"status": "ALREADY_COMPLETED"})) }],
            }),
        },
        Case {
            name: "replicate",
            build: |http| Arc::new(crate::replicate::Replicate::new(key(), http)),
            job: job(crate::replicate::SDXL, json!({})),
            before: vec![],
            refusals: vec![
                (402, json!({"title": "Insufficient credit", "detail": "{}", "status": 402}), Budget),
                (422, json!({"title": "Input validation failed", "detail": "{}", "status": 422}), UnsupportedInput),
                (429, json!({"detail": "{}", "status": 429}), RateLimited),
            ],
            queue: Some(Queue {
                created: prediction("starting", Value::Null),
                finished: vec![ok(prediction("succeeded", json!(["https://replicate.delivery/a.png"])))],
                file: Some(png(2, 2)),
                cancel: vec![ok(prediction("succeeded", json!(["https://replicate.delivery/a.png"])))],
            }),
        },
        Case {
            name: "stability",
            build: |http| Arc::new(crate::stability::Stability::new(key(), http)),
            job: job(crate::stability::CORE, json!({})),
            before: vec![],
            refusals: vec![
                (400, json!({"id": "public", "name": "bad_request", "errors": ["prompt: {}"]}), UnsupportedInput),
                (429, json!({"id": "public", "name": "rate_limit_exceeded", "errors": ["{}"]}), RateLimited),
            ],
            queue: None,
        },
        Case {
            name: "magnific",
            build: |http| Arc::new(crate::magnific::Magnific::new(key(), http)),
            job: upscale,
            before: vec![],
            refusals: vec![
                (400, json!({"message": "{}", "request_id": "public"}), UnsupportedInput),
                (400, json!({"message": "Validation error", "invalid_params": [{"reason": "{}", "name": "image"}]}), UnsupportedInput),
                (401, json!({"message": "{}"}), Auth),
            ],
            queue: Some(Queue {
                created: json!({"data": {"task_id": UUID, "status": "CREATED", "generated": []}}),
                finished: vec![ok(json!({"data": {"task_id": UUID, "status": "COMPLETED", "generated": ["https://ai-statics.freepik.com/a.png"]}}))],
                file: Some(png(4, 6)),
                cancel: vec![],
            }),
        },
        Case {
            name: "kling",
            build: |http| Arc::new(crate::kling::Kling::new(key(), http)),
            job: job("kling-v2-5-turbo", json!({})),
            before: vec![],
            refusals: vec![
                (400, json!({"code": 1201, "message": "{}", "request_id": "r1"}), UnsupportedInput),
                (429, json!({"code": 1102, "message": "{}", "request_id": "r1"}), Budget),
                (429, json!({"code": 1302, "message": "{}", "request_id": "r1"}), RateLimited),
            ],
            queue: Some(Queue {
                created: json!({"code": 0, "message": "SUCCEED", "data": {"task_id": "8601", "task_status": "submitted"}}),
                finished: vec![ok(json!({"code": 0, "message": "SUCCEED", "data": {"task_id": "8601", "task_status": "succeed",
                    "task_result": {"videos": [{"id": "v1", "url": "https://cdn.klingai.example.com/v1.mp4", "duration": "5"}]}}}))],
                file: Some(MP4.to_vec()),
                cancel: vec![],
            }),
        },
        Case {
            name: "tripo",
            build: |http| Arc::new(crate::tripo::Tripo::new(key(), http)),
            job: job(crate::tripo::TEXT, json!({"model_version": "v3.1-20260211"})),
            before: vec![],
            refusals: vec![
                (400, json!({"code": 1004, "message": "{}"}), UnsupportedInput),
                (403, json!({"code": 2010, "message": "{}"}), Budget),
                (429, json!({"code": 2000, "message": "{}"}), RateLimited),
            ],
            queue: Some(Queue {
                created: json!({"code": 0, "data": {"task_id": UUID}}),
                finished: vec![ok(
                    json!({"code": 0, "data": {"task_id": UUID, "status": "success", "output": {"model_url": "https://tripo-data.example.com/model.glb?sig=x"}}}),
                )],
                file: Some(GLB.to_vec()),
                cancel: vec![],
            }),
        },
        Case {
            name: "seedance",
            build: |http| Arc::new(crate::seedance::Seedance::new(key(), http)),
            job: job(crate::seedance::V2_0, json!({})),
            before: vec![],
            refusals: vec![
                (400, json!({"error": {"code": "InvalidParameter", "message": "{}"}}), UnsupportedInput),
                (403, json!({"error": {"code": "AccountOverdueError", "message": "{}"}}), Budget),
                (429, json!({"error": {"code": "ModelAccountRpmRateLimitExceeded", "message": "{}"}}), RateLimited),
            ],
            queue: Some(Queue {
                created: json!({"id": "cgt-1"}),
                finished: vec![seedance_done()],
                file: Some(MP4.to_vec()),
                // It reads the task and deletes nothing: deleting a finished task erases its video.
                cancel: vec![seedance_done()],
            }),
        },
        Case {
            name: "higgsfield",
            build: |http| Arc::new(crate::higgsfield::Higgsfield::new(Secret::new(&format!("fixture-key-id-0001:{KEY}")).unwrap(), http)),
            job: job(crate::higgsfield::SOUL, json!({})),
            before: vec![],
            refusals: vec![
                (422, json!({"detail": "{}"}), UnsupportedInput),
                (403, json!({"detail": "{}"}), Budget),
                (400, json!({"detail": "Maximum number of concurrent requests has been reached: {}"}), RateLimited),
            ],
            queue: Some(Queue {
                created: json!({"status": "queued", "request_id": UUID}),
                finished: vec![ok(json!({"request_id": UUID, "status": "completed", "images": [{"url": "https://cdn.example.com/a.png"}]}))],
                file: Some(png(2, 2)),
                cancel: vec![HttpResponse { status: 400, ..ok(json!({"detail": "Request is already completed"})) }],
            }),
        },
        Case {
            name: "comfy-cloud",
            build: |http| Arc::new(crate::comfy_cloud::ComfyCloud::new(key(), http, Arc::new(|| 0))),
            job: ProviderJob {
                inputs: vec![],
                ..job("comfy-cloud:workflow", json!({"workflow": {"1": {"class_type": "SaveText", "inputs": {"text": "A paper boat"}}}}))
            },
            before: vec![ok(json!({"SaveText": {"input": {"required": {"text": ["STRING", {}]}}, "output": [], "output_node": true, "category": "fixture"}}))],
            refusals: vec![
                (422, json!({"error": {"code": "invalid_workflow", "message": "{}"}}), UnsupportedInput),
                (402, json!({"error": {"code": "insufficient_credits", "message": "{}"}}), Budget),
                (429, json!({"error": {"code": "rate_limited", "message": "{}"}}), RateLimited),
            ],
            queue: Some(Queue {
                created: json!({"id": UUID, "status": "queued"}),
                finished: vec![
                    ok(json!({"id": UUID, "status": "succeeded", "outputs": [{"node_id": "1", "name": "a.png", "type": "image", "id": UUID}]})),
                    HttpResponse {
                        status: 302,
                        headers: vec![("location".into(), "https://storage.googleapis.com/out/a.png?X-Goog-Signature=x".into())],
                        body: vec![],
                    },
                ],
                file: Some(png(2, 2)),
                cancel: vec![ok(json!({"id": UUID, "status": "succeeded"}))],
            }),
        },
        Case {
            name: "google-veo",
            build: |http| Arc::new(crate::google_cloud::veo::Veo::new(&crate::google_cloud::tests::stored(), http, google_clock()).unwrap()),
            job: job(crate::google_cloud::veo::FAST, json!({})),
            before: vec![token()],
            refusals: vec![
                (400, google("INVALID_ARGUMENT"), UnsupportedInput),
                (403, google("PERMISSION_DENIED"), Auth),
                (429, google("RESOURCE_EXHAUSTED"), RateLimited),
            ],
            queue: Some(Queue {
                created: json!({"name": veo}),
                finished: vec![ok(json!({"name": veo, "done": true, "response": {"raiMediaFilteredCount": 0,
                    "videos": [{"bytesBase64Encoded": encode(MP4), "mimeType": "video/mp4"}]}}))],
                file: None,
                cancel: vec![],
            }),
        },
        Case {
            name: "google-tts",
            build: |http| Arc::new(crate::google_cloud::tts::GoogleTts::new(&crate::google_cloud::tests::stored(), http, google_clock()).unwrap()),
            job: job(crate::google_cloud::tts::NEURAL2, json!({"voice": "en-GB-Neural2-A"})),
            before: vec![token()],
            refusals: vec![(400, google("INVALID_ARGUMENT"), UnsupportedInput), (429, google("RESOURCE_EXHAUSTED"), RateLimited)],
            queue: None,
        },
        Case {
            name: "google-gemini-images",
            build: |http| {
                Arc::new(crate::google_cloud::gemini_images::GoogleGeminiImages::new(&crate::google_cloud::tests::stored(), http, google_clock()).unwrap())
            },
            job: job(crate::google_cloud::gemini_images::FLASH, json!({})),
            before: vec![token()],
            refusals: vec![(400, google("INVALID_ARGUMENT"), UnsupportedInput), (429, google("RESOURCE_EXHAUSTED"), RateLimited)],
            queue: None,
        },
        Case {
            name: "gemini-images",
            build: |http| Arc::new(crate::gemini_images::GeminiImages::new(key(), http)),
            job: job(crate::gemini_images::NANO, json!({})),
            before: vec![],
            refusals: vec![
                (400, json!({"error": {"code": "invalid_request", "message": "{}"}}), UnsupportedInput),
                (429, google("RESOURCE_EXHAUSTED"), RateLimited),
            ],
            queue: None,
        },
        Case {
            name: "openai-images",
            build: |http| Arc::new(crate::openai_images::OpenAiImages::new(key(), http)),
            job: job(crate::openai_images::FLARE, json!({})),
            before: vec![],
            refusals: vec![
                (400, openai("invalid_value", "invalid_request_error"), UnsupportedInput),
                (429, openai("insufficient_quota", "insufficient_quota"), Budget),
                (429, openai("rate_limit_exceeded", "rate_limit_error"), RateLimited),
            ],
            queue: None,
        },
        Case {
            name: "litellm-images",
            build: |http| {
                let server = crate::base_url::ServerUrl::parse("https://proxy.example").unwrap();
                Arc::new(crate::litellm_images::LiteLlmImages::new(server, Some(key()), http).unwrap())
            },
            job: job("team/flux-pro", json!({})),
            before: vec![],
            refusals: vec![
                (400, openai("400", "invalid_request_error"), UnsupportedInput),
                (400, openai("400", "budget_exceeded"), Budget),
                (429, openai("rate_limit_exceeded", "rate_limit_error"), RateLimited),
            ],
            queue: None,
        },
        Case {
            name: "openai-audio",
            build: |http| Arc::new(crate::openai_audio::OpenAiAudio::new(key(), http)),
            job: recording(crate::openai_audio::TRANSCRIBE),
            before: vec![],
            refusals: vec![
                (400, openai("invalid_value", "invalid_request_error"), UnsupportedInput),
                (429, openai("rate_limit_exceeded", "rate_limit_error"), RateLimited),
            ],
            queue: None,
        },
        Case {
            name: "deepgram",
            build: |http| Arc::new(crate::deepgram::Deepgram::new(key(), http)),
            job: recording(crate::deepgram::MODEL),
            before: vec![],
            refusals: vec![
                (400, json!({"err_code": "INVALID_AUDIO", "err_msg": "{}", "request_id": "r1"}), UnsupportedInput),
                (402, json!({"err_code": "ASR_PAYMENT_REQUIRED", "err_msg": "{}", "request_id": "r1"}), Budget),
                (429, json!({"err_code": "TOO_MANY_REQUESTS", "err_msg": "{}", "request_id": "r1"}), RateLimited),
            ],
            queue: None,
        },
        Case {
            name: "elevenlabs",
            build: |http| Arc::new(crate::elevenlabs::ElevenLabs::new(key(), http)),
            job: job(crate::elevenlabs::V3, json!({"voice": "JBFqnCBsd6RMkjVDRZzb"})),
            before: vec![],
            refusals: vec![
                (422, listed(), UnsupportedInput),
                (401, json!({"detail": {"status": "quota_exceeded", "message": "{}"}}), Budget),
                (429, json!({"detail": {"status": "too_many_concurrent_requests", "message": "{}"}}), RateLimited),
            ],
            queue: None,
        },
    ]
}
/// The error of a create answered with `status` and `body`, and whether it proved a refusal.
fn create(case: &Case, status: u16, body: Vec<u8>) -> (ProviderError, bool) {
    let refusal = HttpResponse { status, headers: vec![("Retry-After".into(), "9".into())], body };
    let http = Script::new(case.before.iter().cloned().chain([refusal]));
    let provider = (case.build)(http.clone());
    let scope = SubmitContext::new();
    let error = block_on(provider.submit_with_delivery(&case.job, &scope)).unwrap_err();
    assert!(http.is_done(), "{}: the create was sent: {}", case.name, error.message);
    (error, scope.finish_error().is_some())
}

#[test]
fn a_documented_refusal_says_why_and_proves_nothing_was_bought() {
    for case in cases() {
        for (status, body, kind) in &case.refusals {
            let (error, refused) = create(&case, *status, fill(body, "the boat is too long"));
            let name = case.name;
            assert_eq!(error.kind, *kind, "{name} {status}: {}", error.message);
            assert!(refused, "{name} {status}: nothing was made");
            assert!(error.message.contains("the boat is too long"), "{name} {status}: {}", error.message);
            assert!(!error.message.contains("billed"), "{name} {status}: {}", error.message);
        }
    }
}

#[test]
fn a_reason_that_repeats_the_key_or_a_link_is_withheld() {
    for case in cases() {
        for (status, body, kind) in &case.refusals {
            for secret in [KEY, "https://storage.example.test/in.png?X-Signature=abc"] {
                let (error, refused) = create(&case, *status, fill(body, &format!("can't read {secret}")));
                assert_eq!((error.kind, refused), (*kind, true), "{} {status}: a hidden reason changes nothing else", case.name);
                assert!(!error.message.contains(secret) && !error.message.contains("Signature"), "{} {status}: {}", case.name, error.message);
            }
        }
    }
}

/// What the queue does with it: a job that was refused for its rate is sent again after the wait.
#[test]
fn a_rate_limit_keeps_the_wait_it_asked_for() {
    for case in cases() {
        let documented = case.refusals.iter().find(|(_, _, kind)| *kind == ErrorKind::RateLimited);
        // Magnific documents no body for a 429, so its charge stays; the wait is read all the same.
        assert_eq!(documented.is_none(), case.name == "magnific", "{}: a row for its rate limit", case.name);
        let (status, body) = documented.map_or((429, json!({"message": "{}"})), |(status, body, _)| (*status, body.clone()));
        let (error, refused) = create(&case, status, fill(&body, "slow down"));
        assert_eq!((error.kind, error.retry_after_ms), (ErrorKind::RateLimited, Some(9_000)), "{}: {}", case.name, error.message);
        assert_eq!(refused, documented.is_some(), "{}", case.name);
    }
}

fn makes_media(outputs: &[Output]) -> bool {
    matches!(outputs, [Output::Bytes { bytes, .. }] if !bytes.is_empty())
}

#[test]
fn a_file_that_isnt_there_yet_is_fetched_again_without_the_key_or_a_second_job() {
    for case in cases() {
        let Some(queue) = &case.queue else { continue };
        let Some(bytes) = &queue.file else { continue };
        for status in [404, 503] {
            let missing = HttpResponse { status, headers: vec![("Retry-After".into(), "9".into())], body: b"<Error>gone</Error>".to_vec() };
            let replies = case
                .before
                .iter()
                .cloned()
                .chain([ok(queue.created.clone())])
                .chain(queue.finished.iter().cloned())
                .chain([missing])
                .chain(queue.finished.iter().cloned())
                .chain([file(bytes)]);
            let http = Script::new(replies);
            let provider = (case.build)(http.clone());
            let clock = Waited::default();
            let done = block_on(crate::run_to_completion(provider.as_ref(), &case.job, &Never, &clock, RunLimits::default(), |_| {}))
                .unwrap_or_else(|failure| panic!("{} {status}: {failure}", case.name));
            assert!(makes_media(&done.outputs), "{} {status}", case.name);
            assert!(http.is_done(), "{} {status}", case.name);
            assert!(clock.now_ms() >= 9_000, "{} {status}: waited as long as the file's host asked", case.name);
            // Gemini serves the file itself, behind the key.
            let sent = http.sent();
            let fetch = sent.last().unwrap();
            let keyed = fetch.url.contains(KEY) || fetch.headers.iter().any(|(_, value)| value.contains(KEY));
            assert_eq!(keyed, case.name == "gemini-video", "{}: {}", case.name, fetch.url);
        }
    }
}

/// Runs `case`'s job, which is cancelled once it is queued, against `replies` to the cancel and
/// what follows it.
fn cancel(case: &Case, queue: &Queue, replies: impl IntoIterator<Item = HttpResponse>) -> (Result<crate::Completed, crate::RunFailure>, Arc<Script>) {
    let http = Script::new(case.before.iter().cloned().chain([ok(queue.created.clone())]).chain(replies));
    let provider = (case.build)(http.clone());
    let handle = match block_on(provider.submit(&case.job)) {
        Ok(Submission::Queued(handle)) => handle,
        other => panic!("{}: {other:?}", case.name),
    };
    let result = block_on(crate::resume(provider.as_ref(), &handle, &Cancelled, &Waited::default(), RunLimits::default(), |_| {}));
    (result, http)
}

#[test]
fn cancelling_a_finished_job_keeps_its_result() {
    for case in cases() {
        let Some(queue) = &case.queue else { continue };
        // Some providers refuse to stop a finished job and some say it is over: the result is kept
        // either way.
        let replies = queue.cancel.iter().chain(&queue.finished).cloned().chain(queue.file.iter().map(|bytes| file(bytes)));
        let (result, http) = cancel(&case, queue, replies);
        let done = result.unwrap_or_else(|failure| panic!("{}: {failure}", case.name));
        assert!(makes_media(&done.outputs), "{}", case.name);
        assert!(http.sent().iter().all(|request| request.method != HttpMethod::Delete), "{}: nothing is deleted", case.name);
        assert!(http.is_done(), "{}", case.name);
    }
}

/// The providers with a cancel that can be taken too late to stop a job.
#[test]
fn a_job_that_finishes_although_its_cancel_was_taken_keeps_its_result() {
    let taken = [
        ("fal", HttpResponse { status: 202, ..ok(json!({"status": "CANCELLATION_REQUESTED"})) }, json!({"status": "IN_PROGRESS"})),
        ("replicate", ok(prediction("processing", Value::Null)), prediction("processing", Value::Null)),
        ("comfy-cloud", ok(json!({"id": UUID, "status": "running"})), json!({"id": UUID, "status": "running"})),
        ("higgsfield", HttpResponse { status: 202, ..ok(json!({})) }, json!({"request_id": UUID, "status": "in_progress"})),
    ];
    let cases = cases();
    for (name, reply, running) in taken {
        let case = cases.iter().find(|case| case.name == name).unwrap();
        let queue = case.queue.as_ref().unwrap();
        let finished = || queue.finished.iter().cloned().chain(queue.file.iter().map(|bytes| file(bytes)));
        let (result, http) = cancel(case, queue, [reply.clone(), ok(running)].into_iter().chain(finished()));
        assert!(makes_media(&result.unwrap_or_else(|failure| panic!("{name}: {failure}")).outputs), "{name}");
        assert!(http.is_done(), "{name}");
        // One the provider no longer has is over.
        let gone = match name {
            "comfy-cloud" => json!({"error": {"code": "not_found", "message": "no such job"}}),
            _ => json!({"detail": "no such request"}),
        };
        let (result, _) = cancel(case, queue, [reply, HttpResponse { status: 404, ..ok(gone) }]);
        let failure = result.unwrap_err();
        assert!(failure.stopped && failure.error.kind == ErrorKind::Cancelled, "{name}: {failure:?}");
    }
}

#[test]
fn any_other_failed_create_may_have_been_billed() {
    for case in cases() {
        let (_, body, _) = &case.refusals[0];
        let documented = fill(body, "try again");
        for (status, body) in [
            (500, documented.clone()),
            (503, documented.clone()),
            (302, documented),
            (429, b"<html>slow down</html>".to_vec()),
            (402, Vec::new()),
            (400, b"[]".to_vec()),
            (429, b"{\"detail\":\"\",\"message\":\" \",\"error\":null}".to_vec()),
        ] {
            // Higgsfield documents its own 503 as a refusal, unlike the others.
            if case.name == "higgsfield" && status == 503 {
                continue;
            }
            let (error, refused) = create(&case, status, body);
            assert!(!refused, "{} {status}: {}", case.name, error.message);
            assert!(error.message.contains("billed"), "{} {status}: {}", case.name, error.message);
        }
    }
}

/// Seedream answers once, so its filter's verdict on the finished picture comes as an error too.
#[test]
fn a_seedream_picture_withheld_after_it_was_made_may_have_been_billed() {
    let case = cases().into_iter().find(|case| case.name == "seedream").unwrap();
    for (code, made) in [("OutputImageSensitiveContentDetected", true), ("InputTextSensitiveContentDetected", false)] {
        let body = json!({"error": {"code": code, "message": "blocked"}}).to_string().into_bytes();
        let (error, refused) = create(&case, 400, body);
        assert_eq!((error.kind, refused), (ErrorKind::BlockedContent, !made), "{code}");
        assert_eq!(error.message.contains("billed"), made, "{code}: {}", error.message);
    }
}

/// Answers every request alike.
struct Same(HttpResponse);
impl Http for Same {
    fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        Box::pin(async { Ok(self.0.clone()) })
    }
    fn send_no_redirect(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        Box::pin(async { Ok(self.0.clone()) })
    }
}
/// A job the provider already took, for the adapters whose later requests share their words with
/// the create's.
struct Taken {
    service: &'static str,
    build: Build,
    handle: JobHandle,
    /// An error reply's body with `{}` where its message goes.
    body: Value,
    /// Whether the adapter can ask the provider to stop a job.
    stops: bool,
}
fn taken() -> Vec<Taken> {
    let uuid = "7d1b6a3e-2c4f-4b8e-9f10-3a5c7e9b1d24";
    let handle = |id: &str, data: Value| JobHandle { remote_id: id.into(), data };
    let polling = "https://api.bfl.ai/v1/get_result?id=task-1";
    vec![
        Taken {
            service: "Black Forest Labs",
            build: |http| Arc::new(crate::bfl::Bfl::new(key(), http)),
            handle: handle("task-1", json!({"v": 1, "polling_url": polling, "width": 64, "height": 64})),
            body: json!({"detail": "{}"}),
            stops: false,
        },
        Taken {
            service: "Meshy",
            build: |http| Arc::new(crate::meshy::Meshy::new(key(), http)),
            handle: handle("task-1", json!({"v": 1, "type": crate::meshy::TEXT})),
            body: json!({"message": "{}"}),
            stops: false,
        },
        Taken {
            service: "Tripo",
            build: |http| Arc::new(crate::tripo::Tripo::new(key(), http)),
            handle: handle("task-1", json!({"v": 2, "api": "v3", "type": crate::tripo::TEXT})),
            body: json!({"code": 2010, "message": "{}", "suggestion": ""}),
            stops: false,
        },
        Taken {
            service: "Kling",
            build: |http| Arc::new(crate::kling::Kling::new(key(), http)),
            handle: handle("860120339150405712", json!({"v": 1, "path": "videos/text2video"})),
            body: json!({"code": 1102, "message": "{}"}),
            stops: false,
        },
        Taken {
            service: "Seedance",
            build: |http| Arc::new(crate::seedance::Seedance::new(key(), http)),
            handle: handle("cgt-20261023101530-7xk2p", json!({"v": 1, "model": crate::seedance::V2_0})),
            body: json!({"error": {"code": "AccountOverdueError", "message": "{}"}}),
            stops: true,
        },
        Taken {
            service: "Stability AI",
            build: |http| Arc::new(crate::stability::Stability::new(key(), http)),
            handle: handle(&"a".repeat(64), json!({"v": 1, "duration": 30})),
            body: json!({"id": "public", "name": "payment_required", "errors": ["{}"]}),
            stops: false,
        },
        Taken {
            service: "Replicate",
            build: |http| Arc::new(crate::replicate::Replicate::new(key(), http)),
            handle: handle("prediction-1", json!({"v": 1, "model": crate::replicate::HELLO, "shape": "text", "requested": 1})),
            body: json!({"title": "Insufficient credit", "detail": "{}"}),
            stops: true,
        },
        Taken {
            service: "Comfy Cloud",
            build: |http| Arc::new(crate::comfy_cloud::ComfyCloud::new(key(), http, Arc::new(|| 0))),
            handle: handle(uuid, json!({"v": 1})),
            body: json!({"error": {"code": "insufficient_credits", "message": "{}"}}),
            stops: true,
        },
        Taken {
            service: "Higgsfield",
            build: |http| Arc::new(crate::higgsfield::Higgsfield::new(Secret::new(&format!("fixture-key-id-0001:{KEY}")).unwrap(), http)),
            handle: handle(uuid, json!({"v": 1, "model": crate::higgsfield::SOUL, "count": 1})),
            body: json!({"detail": "{}"}),
            stops: true,
        },
    ]
}

/// The provider took the job, so a refused key or empty balance says nothing about the job
/// itself: "add credits, then run again" would have a person buy it twice.
#[test]
fn a_refused_status_check_or_cancel_says_the_job_may_still_run_and_be_billed() {
    for case in taken() {
        let provider = |status: u16, body: Vec<u8>| (case.build)(Arc::new(Same(HttpResponse { status, headers: vec![], body })));
        for status in [401u16, 402, 403, 429, 500] {
            for (body, reason) in [(fill(&case.body, "the boat is not yours"), true), (b"<html>no</html>".to_vec(), false)] {
                let provider = provider(status, body);
                let name = format!("{} {status} {reason}", case.service);
                let mut errors = vec![("status check", block_on(provider.poll(&case.handle)).unwrap_err())];
                if case.stops {
                    // Seedance reads the task before it stops it.
                    let what = if case.service == "Seedance" { "" } else { "cancel request" };
                    errors.push((what, block_on(provider.cancel(&case.handle)).unwrap_err()));
                }
                for (what, error) in errors {
                    let said = &error.message;
                    assert!(said.starts_with(&format!("the {}", case.service)), "{name}: {said}");
                    assert!(said.contains(&format!("{what} failed (HTTP {status})")), "{name}: {said}");
                    assert!(said.ends_with("; a submitted generation may still run and be billed"), "{name}: {said}");
                    // Stability AI documents one kind of 403, about content.
                    let unread = !reason || status == 500 || (case.service == "Stability AI" && status == 403);
                    assert!(unread || said.contains("the boat is not yours"), "{name}: {said}");
                    assert!(!said.contains("run again") && !said.contains("add credits"), "{name}: {said}");
                }
            }
        }
        let echoed = provider(401, fill(&case.body, &format!("bad key {KEY}")));
        let error = block_on(echoed.poll(&case.handle)).unwrap_err();
        assert!(!error.message.contains(KEY) && error.message.contains("may still run and be billed"), "{}: {}", case.service, error.message);
    }
}

/// Past these an account's own limit refuses a job, so the queue keeps it instead (docs/providers.md
/// "Jobs at once").
#[test]
fn providers_with_a_documented_limit_say_so() {
    let http: Arc<dyn Http> = Script::new([]);
    assert_eq!(crate::bfl::Bfl::new(key(), http.clone()).max_jobs_at_once(), Some(6));
    assert_eq!(crate::meshy::Meshy::new(key(), http.clone()).max_jobs_at_once(), Some(10));
    assert_eq!(crate::tripo::Tripo::new(key(), http.clone()).max_jobs_at_once(), Some(5));
    assert_eq!(crate::fal::Fal::new(key(), http).max_jobs_at_once(), None, "fal queues what is over an account's limit");
}

/// Every request of an adapter that can be moved goes to the address set for it, its key with it, and
/// only files are fetched from elsewhere (#1271).
#[test]
fn a_moved_adapter_sends_its_key_to_the_address_set_for_it_only() {
    use crate::base_url::BaseUrl;
    use crate::moved::{Moved, MovedHttp, own_bases};
    const HERE: &str = "https://gateway.example/there";
    let mut moved = Vec::new();
    for case in cases() {
        let Some(bases) = own_bases(case.name) else { continue };
        moved.push(case.name);
        let replies = case.before.into_iter().chain(case.queue.iter().flat_map(|queue| {
            let file = queue.file.clone().map(|bytes| file(&bytes));
            [ok(queue.created.clone())].into_iter().chain(queue.finished.clone()).chain(file)
        }));
        let replies: Vec<_> = if case.queue.is_some() { replies.collect() } else { vec![HttpResponse { status: 401, ..ok(json!({})) }] };
        let script = Script::new(replies);
        let base = BaseUrl::parse(HERE).unwrap();
        let http = Arc::new(MovedHttp::new(script.clone(), bases, base.clone()));
        let provider = Moved::new((case.build)(http), base);
        assert_eq!((provider.custom_base_url(), provider.retry_ambiguous_submit()), (Some(HERE), false), "{}", case.name);
        let submitted = block_on(provider.submit(&case.job));
        if case.queue.is_some() {
            if let Submission::Queued(handle) = submitted.unwrap_or_else(|error| panic!("{}: {error:?}", case.name)) {
                block_on(provider.poll(&handle)).unwrap_or_else(|error| panic!("{}: {error:?}", case.name));
            }
            assert!(script.is_done(), "{}", case.name);
        }
        let sent = script.sent();
        assert!(sent.first().is_some_and(|request| request.url.starts_with("https://gateway.example/there/")), "{}", case.name);
        for request in &sent {
            assert_eq!(request.has_secret(), request.url.starts_with("https://gateway.example/there/"), "{}: {}", case.name, request.url);
        }
    }
    // The two chat clients have no case here: `provider_setup` in the engine sends a job with each.
    let expected = [
        "bfl",
        "deepgram",
        "elevenlabs",
        "fal",
        "gemini-images",
        "gemini-video",
        "higgsfield",
        "kling",
        "magnific",
        "meshy",
        "openai-audio",
        "replicate",
        "runway",
        "seedance",
        "seedream",
        "stability",
        "tripo",
    ];
    moved.sort_unstable();
    moved.dedup();
    assert_eq!(moved, expected);
}
