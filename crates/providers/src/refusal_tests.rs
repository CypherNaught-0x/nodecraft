//! What a refused create says and proves, over the adapters that read it (docs/providers.md
//! "Submission certainty"): a documented refusal clears the paid mark and tells the person what
//! to change; anything else keeps the job possibly billed. No reply's key or link is shown.
use crate::secrets::Secret;
use crate::{BoxFuture, ErrorKind, Http, HttpRequest, HttpResponse, JobInput, Provider, ProviderError, ProviderJob, SubmitContext};
use futures::executor::block_on;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const KEY: &str = "refusal-fixture-key-not-real";

struct One(Mutex<Option<HttpResponse>>);
impl Http for One {
    fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        panic!("a paid create never follows redirects")
    }
    fn send_no_redirect(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        let reply = self.0.lock().unwrap().take().expect("one request only");
        Box::pin(async { Ok(reply) })
    }
}

type Build = fn(Secret, Arc<dyn Http>) -> Arc<dyn Provider>;
struct Case {
    name: &'static str,
    build: Build,
    job: ProviderJob,
    /// Documented refusals of a create: the status, the body with `{}` where its message goes,
    /// and the kind of error it is.
    refusals: Vec<(u16, Value, ErrorKind)>,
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
fn cases() -> Vec<Case> {
    use ErrorKind::{Auth, Budget, RateLimited, UnsupportedInput};
    let picture = nodecraft_media::encode_png(2, 3, &[120; 24], &Default::default()).unwrap();
    let mut upscale = job(crate::magnific::PRECISION_V2, json!({}));
    upscale.inputs = vec![JobInput::Media { role: "image".into(), mime: "image/png".into(), bytes: picture.into() }];
    let listed = || json!({"detail": [{"loc": ["body", "prompt"], "msg": "{}", "type": "value_error"}]});
    vec![
        Case {
            name: "bfl",
            build: |key, http| Arc::new(crate::bfl::Bfl::new(key, http)),
            job: job(crate::bfl::MODEL, json!({"width": 64, "height": 64})),
            refusals: vec![
                (422, listed(), UnsupportedInput),
                (402, json!({"detail": "{}"}), Budget),
                (429, json!({"detail": "{}"}), RateLimited),
                (403, json!({"detail": "{}"}), Auth),
            ],
        },
        Case {
            name: "runway",
            build: |key, http| Arc::new(crate::runway::Runway::new(key, http)),
            job: job(crate::runway::GEN4_5, json!({})),
            refusals: vec![
                (400, json!({"error": "Validation of body failed", "issues": [{"code": "custom", "path": ["promptText"], "message": "{}"}]}), UnsupportedInput),
                (429, json!({"error": "{}"}), RateLimited),
            ],
        },
        Case {
            name: "meshy",
            build: |key, http| Arc::new(crate::meshy::Meshy::new(key, http)),
            job: job(crate::meshy::TEXT, json!({})),
            refusals: vec![
                (400, json!({"message": "{}"}), UnsupportedInput),
                (402, json!({"message": "{}"}), Budget),
                (429, json!({"message": "{}"}), RateLimited),
            ],
        },
        Case {
            name: "seedream",
            build: |key, http| Arc::new(crate::seedream::Seedream::new(key, http)),
            job: job(crate::seedream::MODEL, json!({})),
            refusals: vec![
                (400, json!({"error": {"code": "InvalidParameter", "message": "{}", "param": "size", "type": "BadRequest"}}), UnsupportedInput),
                (429, json!({"error": {"code": "ModelAccountRpmRateLimitExceeded", "message": "{}"}}), RateLimited),
            ],
        },
        Case {
            name: "gemini-video",
            build: |key, http| Arc::new(crate::gemini_video::GeminiVideo::new(key, http)),
            job: job(crate::gemini_video::OMNI_FLASH, json!({})),
            refusals: vec![(400, json!({"error": {"code": "invalid_request", "message": "{}"}}), UnsupportedInput)],
        },
        Case {
            name: "fal",
            build: |key, http| Arc::new(crate::fal::Fal::new(key, http)),
            job: job(crate::fal::FLUX, json!({})),
            refusals: vec![
                (401, json!({"detail": "{}"}), Auth),
                (403, json!({"detail": "User is locked. Reason: Exhausted balance. {}"}), Budget),
                (429, json!({"detail": "{}"}), RateLimited),
            ],
        },
        Case {
            name: "replicate",
            build: |key, http| Arc::new(crate::replicate::Replicate::new(key, http)),
            job: job(crate::replicate::HELLO, json!({})),
            refusals: vec![
                (402, json!({"title": "Insufficient credit", "detail": "{}", "status": 402}), Budget),
                (422, json!({"title": "Input validation failed", "detail": "{}", "status": 422}), UnsupportedInput),
                (429, json!({"detail": "{}", "status": 429}), RateLimited),
            ],
        },
        Case {
            name: "stability",
            build: |key, http| Arc::new(crate::stability::Stability::new(key, http)),
            job: job(crate::stability::CORE, json!({})),
            refusals: vec![
                (400, json!({"id": "public", "name": "bad_request", "errors": ["prompt: {}"]}), UnsupportedInput),
                (429, json!({"id": "public", "name": "rate_limit_exceeded", "errors": ["{}"]}), RateLimited),
            ],
        },
        Case {
            name: "magnific",
            build: |key, http| Arc::new(crate::magnific::Magnific::new(key, http)),
            job: upscale,
            refusals: vec![
                (400, json!({"message": "{}", "request_id": "public"}), UnsupportedInput),
                (400, json!({"message": "Validation error", "invalid_params": [{"reason": "{}", "name": "image"}]}), UnsupportedInput),
                (401, json!({"message": "{}"}), Auth),
            ],
        },
    ]
}
/// The error of a create answered with `status` and `body`, and whether it proved a refusal.
fn create(case: &Case, status: u16, body: Vec<u8>) -> (ProviderError, bool) {
    let http = Arc::new(One(Mutex::new(Some(HttpResponse { status, headers: vec![], body }))));
    let provider = (case.build)(Secret::new(KEY).unwrap(), http);
    let scope = SubmitContext::new();
    let error = block_on(provider.submit_with_delivery(&case.job, &scope)).unwrap_err();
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
            let (error, refused) = create(&case, status, body);
            assert!(!refused, "{} {status}: {}", case.name, error.message);
            assert!(error.message.contains("billed"), "{} {status}: {}", case.name, error.message);
        }
    }
}

/// Past these an account's own limit refuses a job, so the queue keeps it instead (docs/providers.md
/// "Jobs at once").
#[test]
fn providers_with_a_documented_limit_say_so() {
    let http: Arc<dyn Http> = Arc::new(One(Mutex::new(None)));
    let key = || Secret::new(KEY).unwrap();
    assert_eq!(crate::bfl::Bfl::new(key(), http.clone()).max_jobs_at_once(), Some(6));
    assert_eq!(crate::meshy::Meshy::new(key(), http.clone()).max_jobs_at_once(), Some(10));
    assert_eq!(crate::tripo::Tripo::new(key(), http.clone()).max_jobs_at_once(), Some(5));
    assert_eq!(crate::fal::Fal::new(key(), http).max_jobs_at_once(), None, "fal queues what is over an account's limit");
}
