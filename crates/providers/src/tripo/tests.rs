use super::*;
use crate::{HttpMethod, JobInput};
use futures::executor::block_on;
use serde_json::{Value, json};
use std::{collections::VecDeque, sync::Mutex};

const KEY: &str = "tripo-fixture-key-not-real";
const TASK: &str = "1ec04ced-4b87-44f6-a296-beee80777941";
const GLB_FIXTURE: &[u8] = include_bytes!("../fal/fixtures/triangle.glb");
const LINK: &str = "https://tripo-data.cdn.example.com/result/model.glb?sig=abc";

fn key() -> Secret {
    Secret::new(KEY).unwrap()
}
#[derive(Default)]
struct Transport {
    requests: Mutex<Vec<HttpRequest>>,
    replies: Mutex<VecDeque<Result<HttpResponse, ProviderError>>>,
}
impl Transport {
    fn new(replies: Vec<Result<HttpResponse, ProviderError>>) -> Arc<Self> {
        Arc::new(Self { requests: Mutex::new(vec![]), replies: Mutex::new(replies.into()) })
    }
    fn requests(&self) -> Vec<HttpRequest> {
        self.requests.lock().unwrap().clone()
    }
}
impl Http for Transport {
    fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        panic!("legacy send must not run")
    }
    fn send_no_redirect(&self, r: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        self.requests.lock().unwrap().push(r);
        let reply = self.replies.lock().unwrap().pop_front().expect("fixture reply");
        Box::pin(async { reply })
    }
}
fn ok(v: Value) -> Result<HttpResponse, ProviderError> {
    Ok(HttpResponse { status: 200, headers: vec![], body: serde_json::to_vec(&v).unwrap() })
}
fn status(code: u16, v: Value) -> Result<HttpResponse, ProviderError> {
    Ok(HttpResponse { status: code, headers: vec![("Retry-After".into(), "7".into())], body: serde_json::to_vec(&v).unwrap() })
}
fn file(bytes: &[u8]) -> Result<HttpResponse, ProviderError> {
    Ok(HttpResponse { status: 200, headers: vec![], body: bytes.to_vec() })
}
fn png() -> Vec<u8> {
    nodecraft_media::encode_png(2, 2, &[120; 16], &nodecraft_media::Limits::default()).unwrap()
}
fn job(model: &str, inputs: Vec<JobInput>) -> ProviderJob {
    let params = [("model_version".to_owned(), json!("v3.1-20260211"))].into_iter().collect();
    ProviderJob { model: model.into(), params, inputs, idempotency_key: "fixture-operation".into() }
}
fn prompt(text: &str) -> JobInput {
    JobInput::Text { role: "prompt".into(), text: text.into() }
}
fn image(role: &str) -> JobInput {
    JobInput::Media { role: role.into(), mime: "image/png".into(), bytes: Arc::from(png()) }
}
fn body(r: &HttpRequest) -> Value {
    serde_json::from_slice(&r.body).unwrap()
}
fn authorised(r: &HttpRequest) -> bool {
    r.headers.iter().any(|(n, v)| n == "Authorization" && v == &format!("Bearer {KEY}")) && r.secret_headers.contains(&"authorization".to_owned())
}
fn created() -> Result<HttpResponse, ProviderError> {
    ok(json!({"code": 0, "data": {"task_id": TASK}}))
}
fn handle(task: &str) -> JobHandle {
    JobHandle { remote_id: TASK.into(), data: json!({"v": 2, "api": "v3", "type": task}) }
}
/// The handle a NodeCraft from before #1221 saved.
fn old_handle(task: &str) -> JobHandle {
    JobHandle { remote_id: TASK.into(), data: json!({"v": 1, "type": task}) }
}
/// A version 3 task object, finished with `extra` over a plain result.
fn finished(extra: Value) -> Result<HttpResponse, ProviderError> {
    let mut data = json!({
        "task_id": TASK, "type": "text_to_model", "status": "success", "progress": 100,
        "output": {"model_url": LINK, "rendered_image_url": "https://tripo-data.cdn.example.com/result/preview.png"},
        "created_at": "2026-12-23T12:00:00Z", "completed_at": "2026-12-23T12:01:30Z",
    });
    for (name, value) in extra.as_object().unwrap() {
        data[name] = value.clone();
    }
    ok(json!({"code": 0, "data": data}))
}
fn queued(model: &str) -> JobHandle {
    match block_on(Tripo::new(key(), Transport::new(vec![created()])).submit(&job(model, vec![prompt("a red chair")]))) {
        Ok(Submission::Queued(handle)) => handle,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_text_task_sends_the_prompt_and_options_and_queues_a_resumable_handle() {
    let http = Transport::new(vec![created()]);
    let mut j = job(TEXT, vec![prompt("a red chair")]);
    j.params.insert("model_version".into(), json!("v3.5-20261108"));
    j.params.insert("model_seed".into(), json!(7));
    j.params.insert("negative_prompt".into(), json!("blurry"));
    j.params.insert("face_limit".into(), json!(20_000));
    let handle = match block_on(Tripo::new(key(), http.clone()).submit(&j)).unwrap() {
        Submission::Queued(handle) => handle,
        other => panic!("{other:?}"),
    };
    assert_eq!(handle, queued(TEXT));
    assert_eq!(handle, self::handle(TEXT), "the handle says which API the task belongs to");
    let sent = http.requests();
    let [create] = sent.as_slice() else { panic!("one request, got {}", sent.len()) };
    assert_eq!((create.method, create.url.as_str()), (HttpMethod::Post, "https://openapi.tripo3d.ai/v3/generation/text-to-model"));
    assert!(authorised(create));
    assert_eq!(
        body(create),
        json!({"prompt": "a red chair", "model": "v3.5-20261108", "model_seed": 7, "negative_prompt": "blurry", "face_limit": 20000, "texture": true, "pbr": true})
    );
}

#[test]
fn image_and_multiview_tasks_upload_each_image_then_name_its_token_in_view_order() {
    let http = Transport::new(vec![ok(json!({"code": 0, "data": {"file_token": "tok-1"}})), created()]);
    block_on(Tripo::new(key(), http.clone()).submit(&job(IMAGE, vec![image("image")]))).unwrap();
    let sent = http.requests();
    let [upload, create] = sent.as_slice() else { panic!("two requests") };
    assert_eq!(upload.url, "https://openapi.tripo3d.ai/v3/files");
    assert!(authorised(upload));
    let multipart = String::from_utf8_lossy(&upload.body);
    assert!(multipart.contains("name=\"file\"; filename=\"image.png\"") && multipart.contains("Content-Type: image/png"), "{multipart}");
    assert_eq!(create.url, "https://openapi.tripo3d.ai/v3/generation/image-to-model");
    assert_eq!(body(create), json!({"input": "tok-1", "model": "v3.1-20260211", "texture": true, "pbr": true}));

    // Back and front wired in that order: each token goes under its own side.
    let http = Transport::new(vec![
        ok(json!({"code": 0, "data": {"file_token": "tok-back"}})),
        ok(json!({"code": 0, "data": {"file_token": "tok-front"}})),
        created(),
    ]);
    block_on(Tripo::new(key(), http.clone()).submit(&job(MULTIVIEW, vec![image("back"), image("front")]))).unwrap();
    let sent = http.requests();
    assert_eq!(sent.len(), 3);
    let create = sent.last().unwrap();
    assert_eq!(create.url, "https://openapi.tripo3d.ai/v3/generation/multiview-to-model");
    assert_eq!(body(create), json!({"inputs": [{"front": "tok-front"}, {"back": "tok-back"}], "model": "v3.1-20260211", "texture": true, "pbr": true}));
}

#[test]
fn jobs_tripo_cant_take_are_refused_before_anything_is_sent() {
    let long = "x".repeat(1025);
    let jpeg_claim = JobInput::Media { role: "image".into(), mime: "image/jpeg".into(), bytes: Arc::from(png()) };
    let gif = JobInput::Media { role: "image".into(), mime: "image/gif".into(), bytes: Arc::from(png()) };
    let mut bad_version = job(TEXT, vec![prompt("chair")]);
    bad_version.params.insert("model_version".into(), json!("v9"));
    let mut no_version = job(TEXT, vec![prompt("chair")]);
    no_version.params.clear();
    let mut retired = job(TEXT, vec![prompt("chair")]);
    retired.params.insert("model_version".into(), json!("v2.5-20250123"));
    let mut huge_seed = job(TEXT, vec![prompt("chair")]);
    huge_seed.params.insert("model_seed".into(), json!(u64::MAX));
    let mut unknown = job(TEXT, vec![prompt("chair")]);
    unknown.params.insert("quad".into(), json!(true));
    let mut few_faces = job(TEXT, vec![prompt("chair")]);
    few_faces.params.insert("face_limit".into(), json!(10));
    let mut negative_on_image = job(IMAGE, vec![image("image")]);
    negative_on_image.params.insert("negative_prompt".into(), json!("blurry"));
    let cases = [
        job("tripo-v9", vec![prompt("chair")]),
        job(TEXT, vec![]),
        job(TEXT, vec![prompt("   ")]),
        job(TEXT, vec![prompt(&long)]),
        job(TEXT, vec![prompt("chair"), image("image")]),
        job(IMAGE, vec![]),
        job(IMAGE, vec![image("image"), image("image")]),
        job(IMAGE, vec![prompt("chair"), image("image")]),
        job(IMAGE, vec![jpeg_claim]),
        job(IMAGE, vec![gif]),
        job(MULTIVIEW, vec![image("front")]),
        job(MULTIVIEW, vec![image("left"), image("back")]),
        job(MULTIVIEW, vec![image("front"), image("front")]),
        job(MULTIVIEW, vec![image("front"), image("top")]),
        bad_version,
        no_version,
        retired,
        huge_seed,
        unknown,
        few_faces,
        negative_on_image,
    ];
    for (n, j) in cases.iter().enumerate() {
        let http = Transport::new(vec![]);
        let scope = crate::SubmitContext::new();
        let error = block_on(Tripo::new(key(), http.clone()).submit_with_delivery(j, &scope)).unwrap_err();
        assert_eq!(error.kind, ErrorKind::UnsupportedInput, "case {n}: {error:?}");
        assert!(scope.finish_error().is_some(), "case {n}: nothing was sent, so it was not accepted");
        assert!(http.requests().is_empty(), "case {n}");
    }
}

#[test]
fn a_failed_upload_proves_no_task_but_a_lost_create_reply_may_have_billed() {
    let http = Transport::new(vec![status(500, json!({"code": 1000, "message": "boom"}))]);
    let scope = crate::SubmitContext::new();
    let j = job(IMAGE, vec![image("image")]);
    assert_eq!(block_on(Tripo::new(key(), http).submit_with_delivery(&j, &scope)).unwrap_err().kind, ErrorKind::Server);
    assert!(scope.finish_error().is_some(), "an upload creates no task");

    let http = Transport::new(vec![ok(json!({"code": 0, "data": {"file_token": "tok"}})), Err(ProviderError::new(ErrorKind::Network, "reset"))]);
    let scope = crate::SubmitContext::new();
    let error = block_on(Tripo::new(key(), http).submit_with_delivery(&j, &scope)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Network);
    assert!(error.message.contains("billed"), "{}", error.message);
    assert!(scope.finish_error().is_none(), "the task may exist");
    assert!(!Tripo::new(key(), Transport::new(vec![])).retry_ambiguous_submit());
}

#[test]
fn a_documented_refusal_of_the_create_proves_no_task_but_other_failures_may_have_billed() {
    let create = |reply| {
        let scope = crate::SubmitContext::new();
        let error = block_on(Tripo::new(key(), Transport::new(vec![reply])).submit_with_delivery(&job(TEXT, vec![prompt("chair")]), &scope)).unwrap_err();
        (error, scope.finish_error().is_some())
    };
    for (at, code, kind) in [
        (401, 2, ErrorKind::Auth),
        (401, 1002, ErrorKind::Auth),
        (400, 1003, ErrorKind::UnsupportedInput),
        (400, 1004, ErrorKind::UnsupportedInput),
        (400, 2002, ErrorKind::UnsupportedInput),
        (400, 2003, ErrorKind::UnsupportedInput),
        (400, 2004, ErrorKind::UnsupportedInput),
        (400, 2008, ErrorKind::BlockedContent),
        (400, 2015, ErrorKind::UnsupportedInput),
        (404, 4001, ErrorKind::NotFound),
        (429, 1007, ErrorKind::RateLimited),
        (429, 2000, ErrorKind::RateLimited),
        (403, 2010, ErrorKind::Budget),
    ] {
        let (error, refused) = create(status(at, json!({"code": code, "message": "no"})));
        assert_eq!(error.kind, kind, "code {code}");
        assert!(refused, "code {code}: Tripo created no task");
        assert!(!error.message.contains("billed"), "code {code}: {}", error.message);
    }
    // A 5xx, a lost reply, an unparsed body, a code at another status, or one the table doesn't
    // say creates no task may each hide a billed task.
    for (n, reply) in [
        status(500, json!({"code": 1000, "message": "boom"})),
        status(503, json!({"code": 1008})),
        status(503, json!({"code": 2000})),
        Err(ProviderError::new(ErrorKind::Timeout, "lost")),
        Ok(HttpResponse { status: 429, headers: vec![], body: b"<html>slow down</html>".to_vec() }),
        status(200, json!({"code": 2010})),
        status(200, json!({"code": 2008})),
        status(500, json!({"code": 2015})),
        status(400, json!({"code": 2018})),
        // It says no, and names a task all the same.
        status(400, json!({"code": 1004, "data": {"task_id": TASK}})),
    ]
    .into_iter()
    .enumerate()
    {
        let (error, refused) = create(reply);
        assert!(!refused, "case {n}: the task may exist");
        assert!(error.message.contains("billed") || error.kind == ErrorKind::Malformed, "case {n}: {}", error.message);
    }
    // A refusal too large to read is unread.
    let small = Tripo::with_limits(
        key(),
        Transport::new(vec![status(429, json!({"code": 2000, "message": "x".repeat(64)}))]),
        Limits { response_bytes: 32, ..Limits::HARD },
    )
    .unwrap();
    let scope = crate::SubmitContext::new();
    assert!(block_on(small.submit_with_delivery(&job(TEXT, vec![prompt("chair")]), &scope)).is_err());
    assert!(scope.finish_error().is_none(), "an oversized refusal isn't read");
}

#[test]
fn tripo_error_codes_map_to_shared_kinds_without_echoing_the_key() {
    for (http_status, code, kind) in [
        (401, 1002, ErrorKind::Auth),
        (400, 1004, ErrorKind::UnsupportedInput),
        (429, 1007, ErrorKind::RateLimited),
        (429, 2000, ErrorKind::RateLimited),
        (400, 2008, ErrorKind::BlockedContent),
        (403, 2010, ErrorKind::Budget),
        (400, 2015, ErrorKind::UnsupportedInput),
        (500, 1001, ErrorKind::Server),
        (502, 9999, ErrorKind::Server),
        (200, 2010, ErrorKind::Budget),
    ] {
        let reply = status(http_status, json!({"code": code, "message": format!("nope {KEY}"), "suggestion": "x"}));
        let error = block_on(Tripo::new(key(), Transport::new(vec![reply])).submit(&job(TEXT, vec![prompt("chair")]))).unwrap_err();
        assert_eq!(error.kind, kind, "code {code}");
        assert!(!error.message.contains(KEY), "{}", error.message);
        assert_eq!(error.retry_after_ms, Some(7_000));
    }
    // A reply that isn't JSON still fails by its status.
    let html = Ok(HttpResponse { status: 503, headers: vec![], body: b"<html>down</html>".to_vec() });
    let error = block_on(Tripo::new(key(), Transport::new(vec![html])).submit(&job(TEXT, vec![prompt("chair")]))).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Busy);
}

#[test]
fn a_refusal_a_person_can_act_on_says_what_to_do_and_that_nothing_was_charged() {
    for (at, code, what, fix) in [
        (400, 2015, "switched off this model version", "choose another model version on the card"),
        (400, 2008, "content policy", "change the prompt or the image"),
        (403, 2010, "doesn't have enough credits", "add credits at Tripo"),
    ] {
        let reply = || status(at, json!({"code": code, "message": "Fixture reason", "suggestion": "x"}));
        let error = block_on(Tripo::new(key(), Transport::new(vec![reply()])).submit(&job(TEXT, vec![prompt("chair")]))).unwrap_err();
        for wanted in [what, fix, "then run again. Nothing was charged", &format!("(code {code}: Fixture reason)")] {
            assert!(error.message.contains(wanted), "{code}: {}", error.message);
        }
        // The same code about a task Tripo already took says nothing of the kind: that task goes on.
        let error = block_on(Tripo::new(key(), Transport::new(vec![reply()])).poll(&handle(TEXT))).unwrap_err();
        assert!(!error.message.contains("Nothing was charged") && !error.message.contains("run again"), "{code}: {}", error.message);
    }
}

#[test]
fn each_version_takes_a_face_limit_up_to_what_it_makes() {
    for (version, most) in
        [("v3.5-20261108", 2_000_000), ("v3.1-20260211", 1_500_000), ("v3.0-20250812", 1_000_000), ("P2-20260801", 50_000), ("P1-20260311", 20_000)]
    {
        let send = |faces: u64| {
            let http = Transport::new(vec![created()]);
            let mut j = job(TEXT, vec![prompt("chair")]);
            j.params.insert("model_version".into(), json!(version));
            j.params.insert("face_limit".into(), json!(faces));
            (block_on(Tripo::new(key(), http.clone()).submit(&j)), http.requests().len())
        };
        assert!(matches!(send(most), (Ok(_), 1)), "{version}");
        let (refused, sent) = send(most + 1_000);
        let error = refused.unwrap_err();
        assert_eq!((error.kind, sent), (ErrorKind::UnsupportedInput, 0), "{version}: refused before anything is sent");
        assert!(error.message.contains(&format!("a face limit of 1000 to {most}; change it on the card")), "{}", error.message);
    }
}

#[test]
fn polling_reports_progress_and_downloads_the_model_without_the_key() {
    let http = Transport::new(vec![
        // A queued task already shows the credits it reserved.
        ok(json!({"code": 0, "data": {"task_id": TASK, "type": "text_to_model", "status": "queued", "credits_consumed": 20}})),
        ok(json!({"code": 0, "data": {"task_id": TASK, "type": "text_to_model", "status": "running", "progress": 40}})),
        ok(json!({"code": 0, "data": {"task_id": TASK, "type": "text_to_model", "status": "running"}})),
        finished(json!({"files_expired": false})),
        file(GLB_FIXTURE),
    ]);
    let tripo = Tripo::new(key(), http.clone());
    let h = handle(TEXT);
    let running = |fraction| JobProgress::Running { fraction, message: None, partial: None };
    assert_eq!(block_on(tripo.poll(&h)).unwrap(), JobProgress::Queued { position: None });
    assert_eq!(block_on(tripo.poll(&h)).unwrap(), running(Some(0.4)));
    assert_eq!(block_on(tripo.poll(&h)).unwrap(), running(None));
    let JobProgress::Done(done) = block_on(tripo.poll(&h)).unwrap() else { panic!("done") };
    assert_eq!(done.outputs, vec![Output::Bytes { mime: GLB.into(), bytes: Arc::from(GLB_FIXTURE) }]);
    let sent = http.requests();
    assert_eq!(sent.first().unwrap().url, format!("https://openapi.tripo3d.ai/v3/tasks/{TASK}"));
    assert!(authorised(sent.first().unwrap()));
    let download = sent.last().unwrap();
    assert_eq!(download.url, LINK);
    assert!(download.headers.iter().all(|(_, v)| !v.contains(KEY)), "the key never goes to the storage host");
}

#[test]
fn a_task_from_before_version_3_is_followed_on_version_2_to_its_result() {
    let old = |data: Value| {
        let mut data = data;
        data["task_id"] = json!(TASK);
        ok(json!({"code": 0, "data": data}))
    };
    let http = Transport::new(vec![
        old(json!({"status": "queued", "queuing_num": 3, "progress": 0})),
        old(json!({"status": "running", "progress": 40, "queuing_num": -1})),
        old(json!({"status": "success", "progress": 100, "consumed_credit": 30, "output": {"model": "https://other.example.com/m.glb", "pbr_model": LINK}})),
        file(GLB_FIXTURE),
    ]);
    let tripo = Tripo::new(key(), http.clone());
    let h = old_handle(TEXT);
    assert_eq!(block_on(tripo.poll(&h)).unwrap(), JobProgress::Queued { position: Some(3) });
    assert_eq!(block_on(tripo.poll(&h)).unwrap(), JobProgress::Running { fraction: Some(0.4), message: None, partial: None });
    let JobProgress::Done(done) = block_on(tripo.poll(&h)).unwrap() else { panic!("done") };
    assert_eq!(done.outputs, vec![Output::Bytes { mime: GLB.into(), bytes: Arc::from(GLB_FIXTURE) }]);
    assert_eq!(done.usage.cost.map(|money| money.micros), Some(300_000), "version 2's name for the credits");
    let sent = http.requests();
    assert_eq!(sent.len(), 4);
    for poll in sent.iter().take(3) {
        assert_eq!((poll.method, poll.url.as_str()), (HttpMethod::Get, format!("https://api.tripo3d.ai/v2/openapi/task/{TASK}").as_str()));
        assert!(authorised(poll));
    }
    // Neither version answers in the other's words.
    let version_2 = json!({"status": "success", "consumed_credit": 30, "output": {"pbr_model": LINK}});
    let error = block_on(Tripo::new(key(), Transport::new(vec![old(version_2)])).poll(&handle(TEXT))).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
    for (state, kind) in [
        ("banned", ErrorKind::BlockedContent),
        ("failed", ErrorKind::JobFailed),
        ("expired", ErrorKind::JobFailed),
        ("cancelled", ErrorKind::Cancelled),
        ("unknown", ErrorKind::JobFailed),
    ] {
        match block_on(Tripo::new(key(), Transport::new(vec![old(json!({"status": state}))])).poll(&h)).unwrap() {
            JobProgress::Failed(error) => assert_eq!(error.kind, kind, "{state}"),
            other => panic!("{state}: {other:?}"),
        }
    }
    let error = block_on(Tripo::new(key(), Transport::new(vec![old(json!({"status": "dancing"}))])).poll(&h)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
}

#[test]
fn a_finished_task_is_charged_the_credits_tripo_deducted() {
    let cost = |credits: Value| {
        let http = Transport::new(vec![finished(json!({"credits_consumed": credits, "cost_amount": "9.99", "currency": "USD"})), file(GLB_FIXTURE)]);
        let JobProgress::Done(done) = block_on(Tripo::new(key(), http).poll(&handle(TEXT))).unwrap() else { panic!("done") };
        assert_eq!((done.usage.billable_units, done.outputs.len()), (None, 1));
        done.usage.cost.map(|money| (money.currency, money.micros))
    };
    assert_eq!(cost(json!(40)), Some((nodecraft_types::Currency::USD, 400_000)), "$0.01 a credit");
    assert_eq!(cost(json!(20.25)), Some((nodecraft_types::Currency::USD, 202_500)));
    // Nothing usable said: the estimate stands, and the model is kept.
    for bad in [json!(null), json!(0), json!(-30), json!("free"), json!(1e300)] {
        assert_eq!(cost(bad.clone()), None, "{bad}");
    }
}

#[test]
fn a_model_tripo_has_deleted_ends_the_job_and_an_unknown_state_does_not() {
    // Seven days after the task Tripo leaves `output` out.
    let gone = ok(json!({"code": 0, "data": {"task_id": TASK, "status": "success", "files_expired": true, "credits_consumed": 40}}));
    let JobProgress::Failed(error) = block_on(Tripo::new(key(), Transport::new(vec![gone])).poll(&handle(TEXT))).unwrap() else { panic!("over") };
    assert!(!error.is_transient(), "asking again never brings it back");
    for wanted in ["keeps files for 7 days", "The task was billed", "run again to make a new model, which is billed again"] {
        assert!(error.message.contains(wanted), "{}", error.message);
    }
    for state in ["unknown", "archiving"] {
        let reply = ok(json!({"code": 0, "data": {"task_id": TASK, "status": state}}));
        let progress = block_on(Tripo::new(key(), Transport::new(vec![reply])).poll(&handle(TEXT))).unwrap();
        assert_eq!(progress, JobProgress::Running { fraction: None, message: None, partial: None }, "{state} is neither success nor failure");
    }
}

#[test]
fn terminal_failures_and_hostile_status_replies_are_errors_not_results() {
    let tripo = |reply| Tripo::new(key(), Transport::new(vec![reply]));
    for (state, kind) in
        [("banned", ErrorKind::BlockedContent), ("failed", ErrorKind::JobFailed), ("expired", ErrorKind::JobFailed), ("cancelled", ErrorKind::Cancelled)]
    {
        // The reason's number isn't one of a refused request: 2010 here is no empty account.
        let why = format!("mesh fixture reason {KEY}");
        let reply = ok(json!({"code": 0, "data": {"task_id": TASK, "status": state, "error_code": 2010, "error_message": "mesh fixture reason"}}));
        match block_on(tripo(reply).poll(&handle(IMAGE))).unwrap() {
            JobProgress::Failed(error) => {
                assert_eq!(error.kind, kind, "{state}");
                assert!(error.message.ends_with(": mesh fixture reason"), "{state}: {}", error.message);
            }
            other => panic!("{state}: {other:?}"),
        }
        let reply = ok(json!({"code": 0, "data": {"task_id": TASK, "status": state, "error_message": why}}));
        match block_on(tripo(reply).poll(&handle(IMAGE))).unwrap() {
            JobProgress::Failed(error) => assert!(!error.message.contains(KEY), "{}", error.message),
            other => panic!("{state}: {other:?}"),
        }
    }
    let success = |output: Value| ok(json!({"code": 0, "data": {"task_id": TASK, "status": "success", "output": output}}));
    for (n, reply) in [
        ok(json!({"code": 0, "data": {"task_id": "someone-else", "status": "queued"}})),
        ok(json!({"code": 0, "data": {"task_id": TASK}})),
        ok(json!({"code": 0})),
        success(json!({})),
        success(json!({"model_url": "http://cdn.example.com/m.glb"})),
        success(json!({"model_url": "https://127.0.0.1/m.glb"})),
        success(json!({"model_url": "https://localhost/m.glb"})),
        success(json!({"model_url": "https://localhost.localdomain/m.glb"})),
        success(json!({"model_url": "https://metadata.google.internal/m.glb"})),
        success(json!({"model_url": "https://printer.local/m.glb"})),
        success(json!({"model_url": "https://app.localhost./m.glb"})),
        success(json!({"model_url": "https://[::1]/m.glb"})),
        success(json!({"model_url": "https://user:pw@cdn.example.com/m.glb"})),
        success(json!({"model_url": "https://cdn.example.com:8443/m.glb"})),
        success(json!({"model_url": format!("https://cdn.example.com/{KEY}.glb")})),
        Ok(HttpResponse { status: 200, headers: vec![], body: b"not json".to_vec() }),
    ]
    .into_iter()
    .enumerate()
    {
        let error = block_on(tripo(reply).poll(&handle(IMAGE))).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed, "case {n}: {error:?}");
    }
    // A forged handle never reaches a URL.
    for h in [
        JobHandle { remote_id: "../../upload".into(), data: json!({"v": 1, "type": TEXT}) },
        JobHandle { remote_id: TASK.into(), data: json!({"v": 2, "type": TEXT}) },
        JobHandle { remote_id: TASK.into(), data: json!({"v": 2, "api": "v2", "type": TEXT}) },
        JobHandle { remote_id: TASK.into(), data: json!({"v": 1, "api": "v3", "type": TEXT}) },
        JobHandle { remote_id: TASK.into(), data: json!({"v": 3, "api": "v3", "type": TEXT}) },
        JobHandle { remote_id: TASK.into(), data: json!({"v": 2, "api": "v3", "type": "rig"}) },
        JobHandle { remote_id: TASK.into(), data: json!({"v": 1, "type": "rig"}) },
    ] {
        let http = Transport::new(vec![]);
        assert!(block_on(Tripo::new(key(), http.clone()).poll(&h)).is_err());
        assert!(http.requests().is_empty());
    }
}

#[test]
fn only_a_whole_glb_within_the_limit_is_accepted_as_the_model() {
    let finished = || finished(json!({}));
    let mut truncated = GLB_FIXTURE.to_vec();
    truncated.pop();
    let mut version_one = GLB_FIXTURE.to_vec();
    version_one[4] = 1;
    for (n, bytes) in [truncated, version_one, b"glTF".to_vec(), b"<html>expired</html>".to_vec(), vec![]].into_iter().enumerate() {
        let error = block_on(Tripo::new(key(), Transport::new(vec![finished(), file(&bytes)])).poll(&handle(TEXT))).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed, "case {n}");
    }
    let expired = Ok(HttpResponse { status: 403, headers: vec![], body: b"AccessDenied".to_vec() });
    let error = block_on(Tripo::new(key(), Transport::new(vec![finished(), expired])).poll(&handle(TEXT))).unwrap_err();
    assert!(error.message.contains("has expired (HTTP 403)") && error.message.contains("billed once and isn't bought again"), "{}", error.message);
    // An expired link is retried (the next poll hands out a fresh one), never given up as permanent.
    assert!(error.is_transient(), "{error:?}");
    for status in [404, 500] {
        let failed = Ok(HttpResponse { status, headers: vec![], body: vec![] });
        let error = block_on(Tripo::new(key(), Transport::new(vec![finished(), failed])).poll(&handle(TEXT))).unwrap_err();
        assert!(error.is_transient(), "{status}: {error:?}");
    }
    let small = Limits { output_bytes: GLB_FIXTURE.len() - 1, ..Limits::HARD };
    let tripo = Tripo::with_limits(key(), Transport::new(vec![finished(), file(GLB_FIXTURE)]), small).unwrap();
    assert_eq!(block_on(tripo.poll(&handle(TEXT))).unwrap_err().kind, ErrorKind::Malformed);
    assert!(Tripo::with_limits(key(), Transport::new(vec![]), Limits { output_bytes: usize::MAX, ..Limits::HARD }).is_err());
}

#[test]
fn tripo_cannot_cancel_and_polls_patiently() {
    let tripo = Tripo::new(key(), Transport::new(vec![]));
    assert_eq!(block_on(tripo.cancel(&handle(TEXT))).unwrap_err().kind, ErrorKind::UnsupportedInput);
    assert_eq!(tripo.poll_interval_ms(&JobProgress::Queued { position: None }), 3_000);
    assert_eq!(tripo.id(), "tripo");
}
