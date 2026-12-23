use super::*;
use crate::{HttpMethod, JobInput, SubmitContext};
use futures::executor::block_on;
use serde_json::json;
use std::collections::VecDeque;
use std::sync::Mutex;

const KEY: &str = "public-bfl-fixture";
const ID: &str = "public_task_33";
const POLL: &str = "https://api.eu1.bfl.ai/v1/get_result?id=public_task_33";
const IMAGE: &str = "https://delivery.eu1.bfl.ai/image.png?signature=public";
struct Wire {
    requests: Mutex<Vec<HttpRequest>>,
    replies: Mutex<VecDeque<Result<HttpResponse, ProviderError>>>,
}
impl Wire {
    fn new(replies: impl IntoIterator<Item = HttpResponse>) -> Arc<Self> {
        Arc::new(Self { requests: Mutex::default(), replies: Mutex::new(replies.into_iter().map(Ok).collect()) })
    }
}
impl Http for Wire {
    fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        panic!("redirect-capable transport")
    }
    fn send_no_redirect(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        self.requests.lock().unwrap().push(request);
        let reply = self.replies.lock().unwrap().pop_front().expect("unexpected request");
        Box::pin(async move { reply })
    }
}
fn provider(wire: Arc<Wire>) -> Bfl {
    Bfl::new(Secret::new(KEY).unwrap(), wire)
}
fn reply(value: serde_json::Value) -> HttpResponse {
    HttpResponse { status: 200, headers: vec![], body: serde_json::to_vec(&value).unwrap() }
}
fn receipt() -> HttpResponse {
    reply(json!({"id":ID,"polling_url":POLL,"cost":1.4}))
}
fn status(value: &str) -> HttpResponse {
    reply(json!({"id":ID,"status":value,"result":{},"progress":0.5}))
}
fn ready(url: &str) -> HttpResponse {
    reply(json!({"id":ID,"status":"Ready","result":{"sample":url},"cost":1.4}))
}
fn png() -> HttpResponse {
    HttpResponse {
        status: 200,
        headers: vec![],
        body: nodecraft_media::encode_png(64, 64, &vec![128; 64 * 64 * 4], &nodecraft_media::Limits::default()).unwrap(),
    }
}
fn job() -> ProviderJob {
    ProviderJob {
        model: MODEL.into(),
        params: json!({"width":64,"height":64,"seed":42}).as_object().unwrap().clone(),
        inputs: vec![JobInput::Text { role: "prompt".into(), text: "A public harbour".into() }],
        idempotency_key: "public-key".into(),
    }
}
fn handle() -> JobHandle {
    JobHandle { remote_id: ID.into(), data: json!({"v":1,"polling_url":POLL,"width":64,"height":64}) }
}

#[test]
fn bfl33_underscore_task_queue_resume_download_and_credential_boundary() {
    let wire = Wire::new([receipt(), status("Pending"), status("Reasoning"), status("Generating"), ready(IMAGE), png()]);
    let p = provider(wire.clone());
    let Submission::Queued(handle) = block_on(p.submit(&job())).unwrap() else { panic!("queue") };
    let saved = serde_json::to_string(&handle).unwrap();
    assert!(!saved.contains(KEY));
    let restored: JobHandle = serde_json::from_str(&saved).unwrap();
    assert_eq!(restored.remote_id, ID);
    assert!(matches!(block_on(p.poll(&restored)).unwrap(), JobProgress::Queued { .. }));
    for _ in 0..2 {
        assert!(matches!(block_on(p.poll(&restored)).unwrap(), JobProgress::Running { fraction: None, .. }));
    }
    let JobProgress::Done(done) = block_on(p.poll(&restored)).unwrap() else { panic!("done") };
    // 1.4 credits at $0.01 each, as the receipt said; the saved handle carried it.
    let cost = Some(nodecraft_types::Money::new(nodecraft_types::Currency::USD, 14_000));
    assert_eq!(done.usage, crate::Usage { cost, ..Default::default() });
    assert_eq!(done.outputs, [Output::Bytes { mime: "image/png".into(), bytes: Arc::from(png().body) }]);
    let requests = wire.requests.lock().unwrap();
    assert_eq!(requests.len(), 6);
    let create = requests.first().unwrap();
    assert_eq!((create.method, create.url.as_str()), (HttpMethod::Post, "https://api.bfl.ai/v1/flux-2-klein-4b"));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&create.body).unwrap(),
        json!({"prompt":"A public harbour","width":64,"height":64,"seed":42,"output_format":"png"})
    );
    for request in requests.iter().take(5) {
        assert_eq!(request.secret_headers, ["x-key"]);
        assert!(request.headers.iter().any(|(name, value)| name == "x-key" && value == KEY));
        assert_eq!(request.max_response_bytes, METADATA_BYTES);
        assert!(!format!("{request:?}").contains(KEY));
    }
    for request in requests.iter().skip(1).take(4) {
        assert_eq!(request.url, POLL);
    }
    let download = requests.last().unwrap();
    assert_eq!(download.url, IMAGE);
    assert!(download.headers.is_empty());
    assert_eq!(download.max_response_bytes, OUTPUT_BYTES);
    assert!(!p.retry_ambiguous_submit());
}

#[test]
fn bfl33_invalid_input_stays_unsent() {
    let mut cases = vec![];
    for (name, value) in [
        ("width", json!(65)),
        ("height", json!(0)),
        ("width", json!(u64::MAX)),
        ("seed", json!(4294967296u64)),
        ("seed", json!(-1)),
        ("webhook_url", json!("https://example.test")),
    ] {
        let mut j = job();
        j.params.insert(name.into(), value);
        cases.push(j);
    }
    let mut j = job();
    j.params = json!({"width":2048,"height":2048}).as_object().unwrap().clone();
    cases.push(j);
    let mut j = job();
    j.model = "unknown".into();
    cases.push(j);
    let mut j = job();
    j.idempotency_key = "x".repeat(257);
    cases.push(j);
    for text in ["".into(), "x".repeat(16385), "bad\0text".into()] {
        let mut j = job();
        j.inputs = vec![JobInput::Text { role: "prompt".into(), text }];
        cases.push(j);
    }
    let mut j = job();
    j.inputs.clear();
    cases.push(j);
    let mut j = job();
    j.inputs.push(JobInput::Media { role: "image".into(), mime: "image/png".into(), bytes: Arc::from(png().body) });
    cases.push(j);
    let wire = Wire::new([]);
    let p = provider(wire.clone());
    for j in cases {
        let scope = SubmitContext::new();
        assert!(block_on(p.submit_with_delivery(&j, &scope)).is_err());
        assert!(scope.finish_error().is_some());
    }
    let scope = SubmitContext::new();
    let p = Bfl::new(Secret::new(&"k".repeat(257)).unwrap(), wire.clone());
    assert!(block_on(p.submit_with_delivery(&job(), &scope)).is_err());
    assert!(scope.finish_error().is_some());
    assert!(wire.requests.lock().unwrap().is_empty());
}

#[test]
fn bfl33_forged_receipts_and_saved_handles_cannot_send_keys_elsewhere() {
    for url in [
        "https://evil.test/v1/get_result?id=public_task_33",
        "http://api.bfl.ai/v1/get_result?id=public_task_33",
        "https://api.bfl.ai.evil.test/v1/get_result?id=public_task_33",
        "https://api.foo.bar.bfl.ai/v1/get_result?id=public_task_33",
        "https://api.eu1.bfl.ai:8443/v1/get_result?id=public_task_33",
        "https://u@api.bfl.ai/v1/get_result?id=public_task_33",
        "https://api.bfl.ai/v1/get_result?id=other",
        "https://api.bfl.ai/v1/get_result?id=public_task_33&extra=1",
        "https://api.bfl.ai/v1/get_result?id=public_task_33#fragment",
        "https://api.bfl.ai/v1/get_result?id=public-bfl-fixture",
        "https://api.bfl.ai/v1/other?id=public_task_33",
        "https://127.0.0.1/v1/get_result?id=public_task_33",
    ] {
        let wire = Wire::new([reply(json!({"id":ID,"polling_url":url}))]);
        let p = provider(wire.clone());
        assert!(block_on(p.submit(&job())).is_err(), "{url}");
        let mut h = handle();
        h.data["polling_url"] = json!(url);
        assert!(block_on(p.poll(&h)).is_err(), "{url}");
        assert_eq!(wire.requests.lock().unwrap().len(), 1);
    }
    for id in ["", "../private", KEY] {
        let wire = Wire::new([]);
        let mut h = handle();
        h.remote_id = id.into();
        assert!(block_on(provider(wire).poll(&h)).is_err());
    }
}

#[test]
fn bfl33_output_origins_dimensions_and_corruption_are_checked() {
    for url in [
        "https://evil.test/image.png",
        "https://delivery.eu1.bfl.ai.evil.test/image.png",
        "https://delivery.a.b.bfl.ai/image.png",
        "https://delivery.eu1.bfl.ai:8443/image.png",
        "http://delivery.eu1.bfl.ai/image.png",
        "https://127.0.0.1/image.png",
        "https://u:password@delivery.eu1.bfl.ai/image.png",
        "https://delivery.eu1.bfl.ai/image.png?key=public-bfl-fixture",
    ] {
        let wire = Wire::new([ready(url)]);
        assert!(block_on(provider(wire.clone()).poll(&handle())).is_err());
        assert_eq!(wire.requests.lock().unwrap().len(), 1);
    }
    let mut wrong = png();
    wrong.body = nodecraft_media::encode_png(32, 32, &vec![128; 32 * 32 * 4], &nodecraft_media::Limits::default()).unwrap();
    let mut corrupt = png();
    corrupt.body.truncate(32);
    let oversized = HttpResponse { body: vec![0; OUTPUT_BYTES + 1], ..png() };
    for bad in [wrong, corrupt, oversized] {
        assert!(block_on(provider(Wire::new([ready(IMAGE), bad])).poll(&handle())).is_err());
    }
    let wire = Wire::new([ready(IMAGE), HttpResponse { status: 403, body: KEY.as_bytes().to_vec(), headers: vec![] }]);
    assert_eq!(block_on(provider(wire).poll(&handle())).unwrap_err().kind, ErrorKind::Server);
}

#[test]
fn bfl33_terminal_states_and_malformed_responses() {
    for (state, kind) in [
        ("Request Moderated", ErrorKind::BlockedContent),
        ("Content Moderated", ErrorKind::BlockedContent),
        ("Task not found", ErrorKind::NotFound),
        ("No Card Generated", ErrorKind::JobFailed),
        ("Error", ErrorKind::JobFailed),
    ] {
        let JobProgress::Failed(error) = block_on(provider(Wire::new([status(state)])).poll(&handle())).unwrap() else { panic!("failed") };
        assert_eq!(error.kind, kind);
    }
    for response in [
        status("unknown"),
        reply(json!({"id":"other","status":"Pending"})),
        reply(json!({"id":ID,"status":"Ready","result":{}})),
        HttpResponse { body: vec![b' '; METADATA_BYTES + 1], ..status("Pending") },
    ] {
        assert!(block_on(provider(Wire::new([response])).poll(&handle())).is_err());
    }
    let duplicate = HttpResponse { body: format!("{{\"id\":\"{ID}\",\"id\":\"other\",\"polling_url\":\"{POLL}\"}}").into_bytes(), ..receipt() };
    assert!(block_on(provider(Wire::new([duplicate])).submit(&job())).is_err());
}

#[test]
fn bfl33_lost_reply_error_redaction_and_unconfirmed_cancel() {
    for code in [202, 302, 400, 401, 402, 403, 404, 408, 422, 429, 500, 503] {
        let wire = Wire::new([HttpResponse { status: code, headers: vec![("retry-after".into(), "2".into())], body: KEY.as_bytes().to_vec() }]);
        let scope = SubmitContext::new();
        let error = block_on(provider(wire).submit_with_delivery(&job(), &scope)).unwrap_err();
        assert!(!error.message.contains(KEY));
        assert_eq!(error.retry_after_ms, Some(2000));
        assert!(scope.finish_error().is_none());
    }
    let wire = Wire::new([]);
    wire.replies.lock().unwrap().push_back(Err(ProviderError::new(ErrorKind::Network, KEY)));
    let p = provider(wire.clone());
    let scope = SubmitContext::new();
    let error = block_on(p.submit_with_delivery(&job(), &scope)).unwrap_err();
    assert!(!error.message.contains(KEY));
    assert!(scope.finish_error().is_none());
    assert!(!p.retry_ambiguous_submit());
    assert_eq!(block_on(p.cancel(&handle())).unwrap_err().kind, ErrorKind::UnsupportedInput);
    assert_eq!(wire.requests.lock().unwrap().len(), 1);
}

#[test]
fn bfl33_catalog_selects_direct_text_to_image_priced_by_output_megapixels() {
    use nodecraft_catalog::{Catalog, Pricing, Wiring};
    use nodecraft_types::Modality;
    let catalog = Catalog::builtin().unwrap();
    let model = catalog.get("bfl.flux-2-klein-4b").unwrap();
    assert_eq!(model.provider_model, MODEL);
    assert_eq!(model.provider, "bfl");
    // Priced from BFL's published per-megapixel rates (#1062).
    assert!(matches!(model.pricing, Pricing::PerOutputMegapixel { .. }));
    assert!(Wiring::new(Modality::Image).with_inline_prompt().fit(model).is_ok());
    assert!(Wiring::new(Modality::Image).with_inline_prompt().with(Modality::Image, 1).fit(model).is_err());
}

/// #1060: each FLUX.2 model posts the same text-to-image body to its own path on the one origin.
#[test]
fn every_flux2_model_posts_to_its_own_path() {
    for model in ["flux-2-klein-4b", "flux-2-klein-9b", "flux-2-pro", "flux-2-max", "flux-2-flex"] {
        let wire = Wire::new([receipt()]);
        let mut j = job();
        j.model = model.into();
        assert!(matches!(block_on(provider(wire.clone()).submit(&j)).unwrap(), Submission::Queued(_)), "{model}");
        let requests = wire.requests.lock().unwrap();
        let [create] = requests.as_slice() else { panic!("{model}") };
        assert_eq!(create.url, format!("https://api.bfl.ai/v1/{model}"));
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&create.body).unwrap()["output_format"], "png");
    }
}

fn edit_job(model: &str) -> ProviderJob {
    ProviderJob {
        model: model.into(),
        params: json!({"seed":7}).as_object().unwrap().clone(),
        inputs: vec![
            JobInput::Text { role: "prompt".into(), text: "Make the sky orange".into() },
            JobInput::Media { role: "image".into(), mime: "image/png".into(), bytes: Arc::from(png().body) },
        ],
        idempotency_key: "public-key".into(),
    }
}

/// #1060: a Kontext edit sends its one image base64-encoded, fixes no output size, and accepts a
/// PNG of any size within BFL's bounds.
#[test]
fn a_kontext_edit_sends_its_image_and_takes_the_size_it_gets() {
    use base64::Engine as _;
    for model in ["flux-kontext-pro", "flux-kontext-max"] {
        let wire = Wire::new([receipt(), ready(IMAGE), png()]);
        let p = provider(wire.clone());
        let Submission::Queued(handle) = block_on(p.submit(&edit_job(model))).unwrap() else { panic!("queue") };
        assert_eq!(
            (handle.data["v"].clone(), handle.data["width"].clone(), handle.data["height"].clone()),
            (json!(2), json!(0), json!(0)),
            "the size follows the input"
        );
        assert!(matches!(block_on(p.poll(&handle)).unwrap(), JobProgress::Done(_)), "{model}");
        let requests = wire.requests.lock().unwrap();
        let create = requests.first().unwrap();
        assert_eq!(create.url, format!("https://api.bfl.ai/v1/{model}"));
        let body: serde_json::Value = serde_json::from_slice(&create.body).unwrap();
        let sent = base64::engine::general_purpose::STANDARD.decode(body["input_image"].as_str().unwrap()).unwrap();
        assert_eq!(sent, png().body, "the image itself, not a link");
        assert_eq!((body["prompt"].as_str(), body["seed"].as_u64(), body["output_format"].as_str()), (Some("Make the sky orange"), Some(7), Some("png")));
        assert!(body.get("width").is_none() && body.get("height").is_none());
    }
}

#[test]
fn a_kontext_edit_refuses_what_it_cannot_send_before_sending_anything() {
    let mut cases = vec![];
    let mut j = edit_job("flux-kontext-pro");
    j.inputs.pop();
    cases.push(j);
    let mut j = edit_job("flux-kontext-pro");
    j.inputs[1] = JobInput::Media { role: "image".into(), mime: "image/jpeg".into(), bytes: Arc::from(png().body) };
    cases.push(j);
    let mut j = edit_job("flux-kontext-pro");
    j.inputs[1] = JobInput::Media { role: "image".into(), mime: "image/png".into(), bytes: Arc::from(vec![0u8; 10 * 1024 * 1024 + 1]) };
    cases.push(j);
    let mut j = edit_job("flux-kontext-pro");
    j.params.insert("width".into(), json!(1024));
    cases.push(j);
    let mut j = edit_job("flux-kontext-pro");
    j.inputs.push(JobInput::Media { role: "image".into(), mime: "image/png".into(), bytes: Arc::from(png().body) });
    cases.push(j);
    // A text-to-image model doesn't take an image, and an edit model isn't a text-to-image one.
    let mut j = edit_job("flux-2-pro");
    j.params.clear();
    cases.push(j);
    let wire = Wire::new([]);
    let p = provider(wire.clone());
    for j in cases {
        assert!(block_on(p.submit(&j)).is_err(), "{:?}", j.model);
    }
    assert!(wire.requests.lock().unwrap().is_empty());
}

/// A receipt that names no usable cost, a handle saved before the cost was kept, and one whose
/// cost was tampered with all leave the job its estimate: none makes it free or loses its result.
#[test]
fn a_missing_or_absurd_cost_keeps_the_estimate_and_the_result() {
    for cost in [json!(null), json!(0), json!(-2), json!("lots"), json!(1e30)] {
        let mut receipt = json!({"id":ID,"polling_url":POLL});
        receipt["cost"] = cost.clone();
        let p = provider(Wire::new([reply(receipt), ready(IMAGE), png()]));
        let Submission::Queued(saved) = block_on(p.submit(&job())).unwrap() else { panic!("queue") };
        assert_eq!(saved.data, handle().data, "{cost}");
        let JobProgress::Done(done) = block_on(p.poll(&saved)).unwrap() else { panic!("done") };
        assert_eq!(done.usage.cost, None, "{cost}");
    }
    for cost in [json!(0), json!(-1), json!("14000"), json!(u64::MAX)] {
        let mut saved = handle();
        saved.data["cost_micros"] = cost.clone();
        let JobProgress::Done(done) = block_on(provider(Wire::new([ready(IMAGE), png()])).poll(&saved)).unwrap() else { panic!("done") };
        assert_eq!((done.outputs.len(), done.usage.cost), (1, None), "{cost}");
    }
    let mut unknown = handle();
    unknown.data["price"] = json!(1);
    assert!(block_on(provider(Wire::new([])).poll(&unknown)).is_err(), "any other field is still refused");
}

/// A saved text-to-image handle (version 1) can't claim an edit's size-free output check, and an
/// edit handle (version 2) must fix no size: both are refused before anything is sent.
#[test]
fn a_forged_handle_cannot_widen_the_output_check() {
    let wire = Wire::new([]);
    let p = provider(wire.clone());
    for data in [
        json!({"v":1,"polling_url":POLL,"width":0,"height":0}),
        json!({"v":2,"polling_url":POLL,"width":64,"height":64}),
        json!({"v":3,"polling_url":POLL,"width":0,"height":0}),
    ] {
        assert!(block_on(p.poll(&JobHandle { remote_id: ID.into(), data: data.clone() })).is_err(), "{data}");
    }
    assert!(wire.requests.lock().unwrap().is_empty());
}

/// An edit's image must read as a whole image, not just start like one.
#[test]
fn a_truncated_edit_image_is_refused() {
    let mut j = edit_job("flux-kontext-pro");
    let mut bytes = png().body;
    bytes.truncate(24);
    j.inputs[1] = JobInput::Media { role: "image".into(), mime: "image/png".into(), bytes: Arc::from(bytes) };
    let wire = Wire::new([]);
    assert!(block_on(provider(wire.clone()).submit(&j)).is_err());
    assert!(wire.requests.lock().unwrap().is_empty());
}
