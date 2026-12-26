use super::*;
use futures::executor::block_on;
use std::sync::Mutex;

const KEY: &str = "sk-litellm-image-fixture-not-real";

struct Wire {
    reply: Result<HttpResponse, ProviderError>,
    /// What each link's download answers, one after the other; another link must not be asked.
    files: Mutex<Vec<(&'static str, Result<HttpResponse, ProviderError>)>>,
    sent: Mutex<Vec<HttpRequest>>,
}
impl Http for Wire {
    fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        panic!("a redirect could carry the key elsewhere")
    }
    fn send_no_redirect(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        let reply = if request.method == HttpMethod::Post {
            self.reply.clone()
        } else {
            let mut files = self.files.lock().unwrap();
            let at = files.iter().position(|(url, _)| *url == request.url).unwrap_or_else(|| panic!("asked {}", request.url));
            files.remove(at).1
        };
        self.sent.lock().unwrap().push(request);
        Box::pin(async move { reply })
    }
}

fn wire(status: u16, body: impl Into<Vec<u8>>) -> Arc<Wire> {
    let headers = vec![("x-litellm-response-cost".to_owned(), "0.04".to_owned())];
    Arc::new(Wire { reply: Ok(HttpResponse { status, headers, body: body.into() }), files: Mutex::default(), sent: Mutex::default() })
}

fn job(params: Value) -> ProviderJob {
    ProviderJob {
        model: "team/flux-pro".into(),
        params: params.as_object().unwrap().clone(),
        inputs: vec![JobInput::Text { role: "prompt".into(), text: "A blue paper boat".into() }],
        idempotency_key: "one".into(),
    }
}

fn run(wire: &Arc<Wire>, job: &ProviderJob) -> Result<Completed, ProviderError> {
    run_at("https://proxy.example/llm", wire, job)
}

fn run_at(server: &str, wire: &Arc<Wire>, job: &ProviderJob) -> Result<Completed, ProviderError> {
    let server = ServerUrl::parse(server).unwrap();
    let provider = LiteLlmImages::new(server, Some(Secret::new(KEY).unwrap()), wire.clone()).unwrap();
    match block_on(provider.submit(job))? {
        Submission::Finished(done) => Ok(done),
        Submission::Queued(_) => panic!("synchronous"),
    }
}

fn png() -> Vec<u8> {
    nodecraft_media::encode_png(8, 8, &[180; 8 * 8 * 4], &Default::default()).unwrap()
}

fn encoded() -> String {
    base64::engine::general_purpose::STANDARD.encode(png())
}

#[test]
fn an_image_is_asked_of_the_proxy_with_its_key_and_reports_its_cost() {
    let wire = wire(200, json!({"created": 1, "data": [{"b64_json": encoded(), "url": null}], "usage": {"input_tokens": 9, "output_tokens": 20}}).to_string());
    let done = run(&wire, &job(json!({"size": "auto", "quality": "auto", "n": 1}))).unwrap();
    assert_eq!(done.outputs, vec![Output::Bytes { mime: "image/png".into(), bytes: png().into() }]);
    assert_eq!(done.usage.cost.unwrap().micros, 40_000);
    assert_eq!((done.usage.input_tokens, done.usage.output_tokens), (Some(9), Some(20)));
    let sent = wire.sent.lock().unwrap();
    let [request] = sent.as_slice() else { panic!("one request") };
    assert_eq!(request.url, "https://proxy.example/llm/v1/images/generations");
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(body, json!({"model": "team/flux-pro", "prompt": "A blue paper boat"}), "settings left alone aren't sent");
    assert!(request.headers.iter().any(|(name, value)| name.eq_ignore_ascii_case("authorization") && value == &format!("Bearer {KEY}")));
}

#[test]
fn chosen_settings_are_sent() {
    let wire = wire(200, json!({"data": [{"b64_json": encoded()}, {"b64_json": encoded()}]}).to_string());
    let done = run(&wire, &job(json!({"size": "1536x1024", "quality": "high", "n": 2}))).unwrap();
    assert_eq!(done.outputs.len(), 2);
    let body: Value = serde_json::from_slice(&wire.sent.lock().unwrap().first().unwrap().body).unwrap();
    assert_eq!((&body["size"], &body["quality"], &body["n"]), (&json!("1536x1024"), &json!("high"), &json!(2)));
}

const LINK: &str = "https://files.example/one.png?signature=abc";

fn file(status: u16, body: Vec<u8>) -> Result<HttpResponse, ProviderError> {
    Ok(HttpResponse { status, headers: vec![], body })
}

/// `wire` whose reply links to each of `files`.
fn linked(files: Vec<(&'static str, Result<HttpResponse, ProviderError>)>, links: &[&str]) -> Arc<Wire> {
    let wire = wire(200, json!({"data": links.iter().map(|url| json!({"url": url})).collect::<Vec<_>>()}).to_string());
    *wire.files.lock().unwrap() = files;
    wire
}

#[test]
fn a_linked_image_is_fetched_without_the_key() {
    let wire = linked(vec![(LINK, file(200, png()))], &[LINK]);
    let done = run(&wire, &job(json!({}))).unwrap();
    assert_eq!(done.outputs, vec![Output::Bytes { mime: "image/png".into(), bytes: png().into() }]);
    assert_eq!(done.usage.cost.unwrap().micros, 40_000);
    let sent = wire.sent.lock().unwrap();
    let [_, download] = sent.as_slice() else { panic!("the request and its file") };
    assert!(download.url == LINK && download.headers.is_empty() && !format!("{download:?}").contains(KEY));
}

/// The images are paid for: their files are asked for again, the images never.
#[test]
fn a_lost_file_is_asked_for_again_and_says_it_was_billed() {
    let lost = || Err(ProviderError::new(ErrorKind::Network, format!("GET {LINK} broke")));
    let wire = linked(vec![(LINK, lost()), (LINK, file(200, png()))], &[LINK]);
    assert_eq!(run(&wire, &job(json!({}))).unwrap().outputs.len(), 1);
    for answers in [[lost(), lost()], [file(403, vec![]), file(403, vec![])]] {
        let wire = linked(answers.into_iter().map(|answer| (LINK, answer)).collect(), &[LINK]);
        let error = run(&wire, &job(json!({}))).unwrap_err();
        assert!(error.message.contains("billed") && !error.message.contains("signature"), "{}", error.message);
        assert_eq!(wire.sent.lock().unwrap().iter().filter(|request| request.method == HttpMethod::Post).count(), 1);
    }
}

#[test]
fn images_that_arrived_are_kept_when_another_is_lost() {
    const OTHER: &str = "https://files.example/two.png";
    let wire = linked(vec![(LINK, file(200, png())), (OTHER, file(404, vec![])), (OTHER, file(404, vec![]))], &[OTHER, LINK]);
    assert_eq!(run(&wire, &job(json!({"n": 2}))).unwrap().outputs.len(), 1);
}

#[test]
fn only_a_server_of_ones_own_network_may_link_into_it() {
    const HOME: &str = "http://192.168.1.5:4000/files/one.png";
    let wire = linked(vec![], &[HOME]);
    assert_eq!(run(&wire, &job(json!({}))).unwrap_err().kind, ErrorKind::Malformed);
    // A server reached by name without encryption links to itself.
    const BOX: &str = "http://gpu-box:4000/files/one.png";
    let keyless = |wire: &Arc<Wire>| {
        let provider = LiteLlmImages::new(ServerUrl::parse("http://gpu-box:4000").unwrap(), None, wire.clone()).unwrap();
        block_on(provider.submit(&job(json!({}))))
    };
    assert!(keyless(&linked(vec![(BOX, file(200, png()))], &[BOX])).is_ok());
    assert!(keyless(&linked(vec![], &["http://gpu-box:9000/one.png"])).is_err());
    assert!(keyless(&linked(vec![], &["http://me:pw@gpu-box:4000/one.png"])).is_err());
    let wire = linked(vec![(HOME, file(200, png()))], &[HOME]);
    assert_eq!(run_at("http://192.168.1.5:4000", &wire, &job(json!({}))).unwrap().outputs.len(), 1);
}

#[test]
fn hostile_replies_are_errors() {
    for body in [
        "".to_owned(),
        "[]".into(),
        "{}".into(),
        json!({"data": []}).to_string(),
        json!({"data": "x"}).to_string(),
        json!({"data": [{}]}).to_string(),
        json!({"data": [{"b64_json": "é not base64"}]}).to_string(),
        json!({"data": [{"b64_json": "aGVsbG8="}]}).to_string(),
        json!({"data": [{"url": "file:///etc/passwd"}]}).to_string(),
        json!({"data": [{"url": "http://files.example/one.png"}]}).to_string(),
        json!({"data": [{"url": "https://user:pw@files.example/one.png"}]}).to_string(),
        json!({"data": [{"b64_json": encoded()}, {"b64_json": encoded()}]}).to_string(),
    ] {
        assert_eq!(run(&wire(200, body.clone()), &job(json!({}))).unwrap_err().kind, ErrorKind::Malformed, "{body}");
    }
}

#[test]
fn refusals_say_why_and_never_repeat_the_key() {
    let said = |status: u16, error: Value| run(&wire(status, json!({"error": error}).to_string()), &job(json!({}))).unwrap_err();
    let budget = said(400, json!({"message": "Budget has been exceeded!", "type": "budget_exceeded", "code": "400"}));
    assert_eq!(budget.kind, ErrorKind::Budget);
    assert!(!budget.message.contains("billed"), "nothing was made: {}", budget.message);
    let auth = said(401, json!({"message": format!("Invalid key {KEY}"), "type": "auth_error", "code": "401"}));
    assert_eq!(auth.kind, ErrorKind::Auth);
    assert!(!auth.message.contains(KEY) && !auth.message.contains("not-real"), "{}", auth.message);
    let model = said(400, json!({"message": "size 1x1 is not supported", "type": "invalid_request_error", "code": "400"}));
    assert!(model.kind == ErrorKind::UnsupportedInput && model.message.contains("size 1x1 is not supported"), "{}", model.message);
    let broken = said(500, json!({"message": "upstream failed", "type": null}));
    assert!(broken.kind == ErrorKind::Server && broken.message.contains("billed"), "{}", broken.message);
}

#[test]
fn bad_jobs_are_refused_before_anything_is_sent() {
    let wire = wire(200, "{}");
    let mut jobs = vec![job(json!({"size": "9x9"})), job(json!({"n": 0})), job(json!({"n": 11})), job(json!({"seed": 1})), job(json!({"quality": 3}))];
    jobs.push(ProviderJob { inputs: vec![], ..job(json!({})) });
    jobs.push(ProviderJob { model: String::new(), ..job(json!({})) });
    for job in jobs {
        assert_eq!(run(&wire, &job).unwrap_err().kind, ErrorKind::UnsupportedInput);
    }
    assert!(wire.sent.lock().unwrap().is_empty());
}

#[test]
fn a_key_never_goes_over_an_open_network() {
    let open = || ServerUrl::parse("http://proxy.example").unwrap();
    assert!(LiteLlmImages::new(open(), Some(Secret::new(KEY).unwrap()), wire(200, "{}")).is_err());
    assert!(LiteLlmImages::new(open(), None, wire(200, "{}")).is_ok(), "a proxy without keys");
}
