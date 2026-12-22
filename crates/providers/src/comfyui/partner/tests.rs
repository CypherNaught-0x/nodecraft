use super::super::ComfyProvider;
use super::*;
use crate::http::{Http, HttpMethod, HttpRequest, HttpResponse};
use crate::provider::{BoxFuture, JobProgress, Provider, ProviderJob, Submission};
use futures::executor::block_on;
use std::sync::{Arc, Mutex};

const KEY: &str = "comfyui-fixture/not-a-real-key";
const OBJECT_INFO: &str = r#"{
  "PartnerImage": {"input": {"required": {"prompt": ["STRING", {}]}}, "output": ["IMAGE"], "api_node": true},
  "LoadImage": {"input": {"required": {"image": [["example.png"], {"image_upload": true}]}}, "output": ["IMAGE"]},
  "SaveImage": {"input": {"required": {"images": ["IMAGE", {}]}}, "output": [], "output_node": true}
}"#;

/// What `/prompt` answers.
#[derive(Clone, Debug)]
enum Answer {
    Queued,
    Status(u16, String),
    Lost,
}

/// A server that records its requests, and which of them would have followed a redirect.
struct Server {
    seen: Mutex<Vec<(HttpRequest, bool)>>,
    prompt: Mutex<Answer>,
    /// Whether the server took the last prompt, whatever it answered.
    listed: bool,
    /// The history entry of any prompt, once one was sent.
    history: Option<Value>,
    /// What the next reads of `/queue` answer once a prompt was sent, before the usual.
    lookups: Mutex<Vec<Answer>>,
    /// The start of a path at which something in front of the server answers, and what it says.
    fronted: Mutex<Option<(&'static str, Answer)>>,
    /// The prompt ends only once it was asked to stop, after this many more reads of the queue.
    ends_after: Option<usize>,
}

impl Server {
    fn new(prompt: Answer, listed: bool, history: Option<Value>) -> Arc<Self> {
        Arc::new(Self {
            seen: Mutex::default(),
            prompt: Mutex::new(prompt),
            listed,
            history,
            lookups: Mutex::default(),
            fronted: Mutex::default(),
            ends_after: None,
        })
    }
    fn fail_lookups(&self, answers: &[Answer]) {
        *self.lookups.lock().unwrap() = answers.iter().rev().cloned().collect();
    }
    fn prompts(&self) -> Vec<(Value, bool)> {
        let seen = self.seen.lock().unwrap();
        seen.iter().filter(|(r, _)| r.url.ends_with("/prompt")).map(|(r, follows)| (serde_json::from_slice(&r.body).unwrap(), *follows)).collect()
    }
    /// Whether the key is in anything but a `/prompt` body.
    fn leaked(&self) -> bool {
        let holds = |text: &str| text.contains(KEY);
        self.seen.lock().unwrap().iter().any(|(r, _)| {
            let body = !r.url.ends_with("/prompt") && holds(&String::from_utf8_lossy(&r.body));
            holds(&r.url) || r.headers.iter().any(|(_, v)| holds(v)) || body
        })
    }
    fn answer(&self, request: HttpRequest, follows: bool) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        let path = request.url.split(":8188").nth(1).unwrap_or_default().to_owned();
        let sent = self.prompts().last().and_then(|(body, _)| body["prompt_id"].as_str().map(str::to_owned));
        let ok = |body: Value| Ok(HttpResponse { status: 200, headers: vec![], body: body.to_string().into_bytes() });
        let fails = |answer: Answer| match answer {
            Answer::Status(status, body) => {
                Ok(HttpResponse { status, headers: vec![("location".into(), "http://elsewhere.example/prompt".into())], body: body.into_bytes() })
            }
            Answer::Queued | Answer::Lost => Err(ProviderError::new(ErrorKind::Network, "the connection was closed")),
        };
        let front = self.fronted.lock().unwrap().clone().filter(|(start, _)| path.starts_with(start));
        let since_stop = {
            let seen = self.seen.lock().unwrap();
            let stopped = seen.iter().position(|(r, _)| r.url.ends_with("/interrupt"));
            stopped.map(|at| seen.iter().skip(at).filter(|(r, _)| r.url.ends_with("/queue")).count())
        };
        let history = self.history.as_ref().filter(|_| self.ends_after.is_none_or(|reads| since_stop.is_some_and(|since| since >= reads)));
        let lookup = if path == "/queue" && sent.is_some() { self.lookups.lock().unwrap().pop() } else { None };
        let reply = match path.as_str() {
            _ if lookup.is_some() => fails(lookup.unwrap()),
            _ if front.is_some() => fails(front.unwrap().1),
            "/object_info" => Ok(HttpResponse { status: 200, headers: vec![], body: OBJECT_INFO.into() }),
            "/queue" if request.method == HttpMethod::Get => {
                let running: Vec<Value> = sent.filter(|_| self.listed && history.is_none()).map(|id| json!([0, id])).into_iter().collect();
                ok(json!({"queue_running": running, "queue_pending": []}))
            }
            _ if path.starts_with("/view") => Ok(HttpResponse { status: 200, headers: vec![], body: b"\x89PNG\r\n\x1a\nimage".to_vec() }),
            "/upload/image" => ok(json!({"name": "stored.png", "subfolder": "", "type": "input"})),
            "/prompt" => match self.prompt.lock().unwrap().clone() {
                Answer::Queued => {
                    let body: Value = serde_json::from_slice(&request.body).unwrap();
                    ok(json!({"prompt_id": body["prompt_id"], "number": 1, "node_errors": {}}))
                }
                answer => fails(answer),
            },
            _ => ok(match (sent, history) {
                (Some(id), Some(entry)) => json!({id: entry}),
                _ => json!({}),
            }),
        };
        self.seen.lock().unwrap().push((request, follows));
        Box::pin(async move { reply })
    }
}

impl Http for Server {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        self.answer(request, true)
    }
    fn send_no_redirect(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        self.answer(request, false)
    }
}

fn provider(server: &Arc<Server>, partners: PartnerNodes) -> ComfyProvider {
    ComfyProvider::new("http://127.0.0.1:8188", None, "salt", server.clone(), Arc::new(|| 0)).unwrap().with_partner_nodes(partners)
}

fn with_key() -> PartnerNodes {
    PartnerNodes::Key(Secret::new(KEY).unwrap())
}

fn job(partner: bool) -> ProviderJob {
    let picture = if partner {
        json!({"class_type": "PartnerImage", "inputs": {"prompt": "a fox"}})
    } else {
        json!({"class_type": "LoadImage", "inputs": {"image": "example.png"}})
    };
    let workflow = json!({"1": picture, "2": {"class_type": "SaveImage", "inputs": {"images": ["1", 0]}}});
    ProviderJob {
        model: "workflow".into(),
        params: json!({"workflow": workflow}).as_object().cloned().unwrap(),
        inputs: vec![],
        idempotency_key: "run:1".into(),
    }
}

fn submit(p: &ComfyProvider, job: &ProviderJob, charged: bool) -> Result<crate::JobHandle, ProviderError> {
    match block_on(p.submit_with_delivery(job, &crate::SubmitContext::new().with_charge(charged)))? {
        Submission::Queued(handle) => Ok(handle),
        Submission::Finished(_) => panic!("ComfyUI jobs are queued"),
    }
}

#[test]
fn the_key_goes_only_with_a_workflow_that_holds_a_partner_node() {
    let server = Server::new(Answer::Queued, true, None);
    let p = provider(&server, with_key());
    assert!(!format!("{:?} {p:?}", p.partners).contains(KEY));
    submit(&p, &job(true), true).unwrap();
    submit(&p, &ProviderJob { idempotency_key: "run:2".into(), ..job(false) }, true).unwrap();
    let prompts = server.prompts();
    assert_eq!(prompts[0].0["extra_data"], json!({KEY_FIELD: KEY}));
    assert!(!prompts[0].1, "it follows no redirect");
    assert_eq!(prompts[1].0.get("extra_data"), None, "a workflow of the server's own nodes gets no key");
    assert_eq!(prompts.len(), 2);
    assert!(!server.leaked());

    // Not turned on for this server: the workflow goes as it is.
    let server = Server::new(Answer::Queued, true, None);
    submit(&provider(&server, PartnerNodes::Off), &job(true), true).unwrap();
    assert_eq!(server.prompts()[0].0.get("extra_data"), None);
}

#[test]
fn a_run_quoted_as_free_never_spends_credits() {
    for (partners, charged, says) in
        [(with_key(), false, "quoted as free"), (PartnerNodes::Unavailable("no Comfy key is stored".into()), true, "no Comfy key is stored")]
    {
        let server = Server::new(Answer::Queued, true, None);
        let p = provider(&server, partners);
        let mut paid = job(true);
        paid.params["workflow"]["3"] = json!({"class_type": "LoadImage", "inputs": {"image": "example.png"}});
        paid.params["workflow"]["4"] = json!({"class_type": "SaveImage", "inputs": {"images": ["3", 0]}});
        paid.inputs = vec![crate::JobInput::Media { role: "3.image".into(), mime: "image/png".into(), bytes: Arc::from(&b"\x89PNG\r\n\x1a\nimage"[..]) }];
        let error = submit(&p, &paid, charged).unwrap_err();
        assert!(error.message.contains(says) && error.message.contains("node 1 (PartnerImage)"), "{error}");
        assert!(!error.is_transient());
        assert!(server.seen.lock().unwrap().iter().all(|(r, _)| r.method == HttpMethod::Get), "nothing was uploaded or queued");
        // The server's own nodes aren't held up.
        submit(&p, &ProviderJob { idempotency_key: "run:2".into(), ..job(false) }, false).unwrap();
    }
}

/// A lost or unreadable answer is never answered by sending again: the server is asked whether it
/// has the prompt.
#[test]
fn a_lost_answer_is_looked_up_and_never_sent_again() {
    let not_found = Answer::Status(404, "no tunnel here".into());
    for answer in [Answer::Lost, Answer::Status(502, "bad gateway".into()), not_found, Answer::Status(200, "<html>".into())] {
        let server = Server::new(answer.clone(), true, None);
        let handle = submit(&provider(&server, with_key()), &job(true), true).unwrap();
        assert_eq!(server.prompts()[0].0["prompt_id"], handle.remote_id.as_str(), "the prompt it took is followed");
        assert!(marked(&handle.data));

        let server = Server::new(answer, false, None);
        let error = submit(&provider(&server, with_key()), &job(true), true).unwrap_err();
        assert!(!error.is_transient(), "{error}");
        assert!(error.message.contains("may still run and spend comfy.org credits"), "{error}");
        assert_eq!(server.prompts().len(), 1);
    }
}

/// While the server can't be asked whether it has the prompt, the prompt is followed: giving it up
/// would leave a paid result behind.
#[test]
fn a_lost_answer_whose_lookup_fails_too_is_followed() {
    for down in [Answer::Lost].into_iter().chain(pages()) {
        let server = Server::new(Answer::Lost, true, None);
        server.fail_lookups(&[down.clone(), down.clone()]);
        let p = provider(&server, with_key());
        let handle = submit(&p, &job(true), true).unwrap();
        assert!(marked(&handle.data));
        assert!(block_on(p.poll(&handle)).unwrap_err().is_transient(), "still away: it is asked again");
        assert!(matches!(block_on(p.poll(&handle)).unwrap(), JobProgress::Running { .. }), "back, and running it");
        assert_eq!(server.prompts().len(), 1);

        // Back, but without the prompt.
        let server = Server::new(Answer::Lost, false, None);
        server.fail_lookups(&[down]);
        let p = provider(&server, with_key());
        let handle = submit(&p, &job(true), true).unwrap();
        let error = block_on(p.poll(&handle)).unwrap_err();
        assert!(error.kind == ErrorKind::NotFound && error.message.contains("may have spent comfy.org credits"), "{error}");
        assert_eq!(server.prompts().len(), 1);
    }
    // An answer that asking again won't change ends the run at once.
    let server = Server::new(Answer::Lost, true, None);
    server.fail_lookups(&[Answer::Status(401, "who are you".into())]);
    let error = submit(&provider(&server, with_key()), &job(true), true).unwrap_err();
    assert!(!error.is_transient() && error.message.contains("may still run and spend comfy.org credits"), "{error}");
}

/// What something in front of a server answers in its place: a tunnel whose server is away, a
/// sign-in page, JSON that is no queue and no history.
fn pages() -> Vec<Answer> {
    let page = |status, body: &str| Answer::Status(status, body.into());
    vec![
        page(404, "no tunnel here"),
        page(410, "no tunnel here"),
        page(400, "bad request"),
        page(502, "bad gateway"),
        page(530, "the origin is unreachable"),
        page(200, "<html>Sign in to go on</html>"),
        page(200, r#"{"error": "sign in first"}"#),
        page(200, r#"{"error": {"message": "sign in first"}}"#),
        page(200, "[]"),
    ]
}

/// The history entry of a prompt that saved a picture.
fn succeeded() -> Value {
    let files = json!([{"filename": "a.png", "subfolder": "", "type": "output"}]);
    json!({"outputs": {"2": {"images": files}}, "status": {"status_str": "success", "completed": true, "messages": []}})
}

/// A tunnel answers "not found" for a server that is away. Only the server itself, asked, can say
/// that it doesn't have a prompt that may have been paid for.
#[test]
fn a_not_found_page_does_not_say_that_a_paid_prompt_is_gone() {
    for (missing, kind) in [("/queue", ErrorKind::Network), ("/history", ErrorKind::Network), ("/view", ErrorKind::Server)] {
        let server = Server::new(Answer::Queued, false, Some(succeeded()));
        let p = provider(&server, with_key());
        let handle = submit(&p, &job(true), true).unwrap();
        *server.fronted.lock().unwrap() = Some((missing, Answer::Status(404, "no tunnel here".into())));
        let error = block_on(p.poll(&handle)).unwrap_err();
        assert!(error.kind == kind && error.message.contains("HTTP 404: no tunnel here"), "{missing}: {error}");
        if missing != "/view" {
            assert_eq!(block_on(p.cancel(&handle)).unwrap_err().kind, kind, "{missing}: nothing says that it was stopped");
            assert_eq!(submit(&p, &job(true), true).unwrap_err().kind, kind, "{missing}: nor that it was never sent");
        }
        // A prompt that cost nothing ends at once: running it again is free.
        let free = crate::JobHandle { data: Value::Null, ..handle };
        assert_eq!(block_on(p.poll(&free)).unwrap_err().kind, ErrorKind::NotFound, "{missing}");
        assert_eq!(server.prompts().len(), 1);
    }
}

/// Whatever answers in ComfyUI's place, only a queue and a history that were read say where a paid
/// prompt is, or that it is gone.
#[test]
fn no_other_answer_than_comfyuis_own_lets_go_of_a_paid_prompt() {
    for page in pages() {
        for path in ["/queue", "/history"] {
            let what = format!("{path}: {page:?}");
            let server = Server::new(Answer::Queued, false, Some(succeeded()));
            let p = provider(&server, with_key());
            let handle = submit(&p, &job(true), true).unwrap();
            *server.fronted.lock().unwrap() = Some((path, page.clone()));
            for error in [
                block_on(p.poll(&handle)).unwrap_err(),
                block_on(p.cancel(&handle)).unwrap_err(),
                // Looked for before it is sent again.
                submit(&p, &job(true), true).unwrap_err(),
            ] {
                assert!(error.kind == ErrorKind::Network && error.message.contains("ComfyUI didn't answer at the server's address"), "{what}: {error}");
            }
            *server.fronted.lock().unwrap() = None;
            assert!(matches!(block_on(p.poll(&handle)).unwrap(), JobProgress::Done(_)), "{what}: it was there all along");
            assert_eq!(server.prompts().len(), 1, "{what}");
        }
    }
    // A sign-in page instead of the file: tried again, and the prompt is kept.
    let server = Server::new(Answer::Queued, false, Some(succeeded()));
    let p = provider(&server, with_key());
    let handle = submit(&p, &job(true), true).unwrap();
    *server.fronted.lock().unwrap() = Some(("/view", Answer::Status(200, "<html>Sign in to go on</html>".into())));
    let error = block_on(p.poll(&handle)).unwrap_err();
    assert!(error.kind == ErrorKind::Server && error.message.contains("didn't hand over a file"), "{error}");
}

/// A server that can't be reached, whatever is shown in its place, is asked again until the time is
/// up, and that never counts as an answer about the prompt.
#[test]
fn a_page_in_front_of_the_server_is_outlasted_like_a_lost_connection() {
    let limits = crate::RunLimits { charged: true, outlast_outages: true, ..Default::default() };
    for page in pages() {
        for back in [true, false] {
            let server = Server::new(Answer::Queued, false, Some(succeeded()));
            let p = provider(&server, with_key());
            let (clock, mut asked) = (Skipping(0.into()), 0);
            let ended = block_on(crate::run_to_completion(&p, &job(true), &Never, &clock, limits, |update| match update {
                crate::RunUpdate::Submitted(_) => *server.fronted.lock().unwrap() = Some(("/queue", page.clone())),
                crate::RunUpdate::PollRetry(_) => {
                    asked += 1;
                    if back && asked == 50 {
                        *server.fronted.lock().unwrap() = None;
                    }
                }
                _ => {}
            }));
            if back {
                assert_eq!(ended.map(|done| done.outputs.len()).map_err(|failure| failure.error), Ok(1), "{page:?}");
            } else {
                let failure = ended.unwrap_err();
                assert!(!failure.answered && failure.unfinished().is_some(), "{page:?}: {failure:?}");
                assert!(crate::Clock::now_ms(&clock) >= limits.deadline_ms, "{page:?}: given up after {asked} tries");
            }
            assert_eq!(server.prompts().len(), 1, "{page:?}");
        }
    }
}

/// A stop follows the rule of every provider (`task::stop`): what became of the prompt decides, not
/// that ComfyUI took the interrupt. It stops only between two steps, so a prompt in its last one
/// still finishes, however long that takes, and nothing says that the stop was refused.
#[test]
fn a_prompt_that_finishes_although_it_was_stopped_keeps_its_result() {
    let stop = |history: Option<Value>, ends_after: Option<usize>, paid: bool| {
        let server = Arc::new(Server { ends_after, ..Arc::into_inner(Server::new(Answer::Queued, true, history)).unwrap() });
        let p = provider(&server, with_key());
        let handle = submit(&p, &job(true), true).unwrap();
        let handle = if paid { handle } else { crate::JobHandle { data: Value::Null, ..handle } };
        let mut said = Vec::new();
        let ended = block_on(crate::resume(&p, &handle, &Pressed, &Skipping(0.into()), crate::RunLimits::default(), |update| match update {
            crate::RunUpdate::Stopping(_) => said.push("stopping"),
            crate::RunUpdate::CancelRefused(_) => said.push("refused"),
            _ => {}
        }));
        (ended, said, server)
    };
    for paid in [true, false] {
        // Done before the stop, just after it, some steps later, and long after it.
        for (ends_after, says) in [(None, vec![]), (Some(0), vec![]), (Some(4), vec![]), (Some(200), vec!["stopping"])] {
            let what = format!("paid: {paid}, ends after: {ends_after:?}");
            let (ended, said, server) = stop(Some(succeeded()), ends_after, paid);
            assert_eq!(ended.map(|done| done.outputs.len()).map_err(|failure| failure.error), Ok(1), "{what}");
            assert_eq!((said, server.prompts().len()), (says, 1), "{what}");
        }
        // One that ends without a result was stopped.
        for ends_after in [None, Some(0), Some(4), Some(200)] {
            let failure = stop(Some(failed("it broke")), ends_after, paid).0.unwrap_err();
            assert!(failure.stopped && failure.error.kind == ErrorKind::Cancelled, "paid: {paid}, ends after: {ends_after:?}: {failure:?}");
        }
    }
}

/// What a run may have paid for doesn't change when its key is removed, or can't be read, before the
/// card runs again.
#[test]
fn a_paid_prompt_is_followed_as_paid_without_the_key_too() {
    for partners in [PartnerNodes::Off, PartnerNodes::Unavailable("no Comfy key is stored".into())] {
        let server = Server::new(Answer::Queued, false, Some(succeeded()));
        let first = submit(&provider(&server, with_key()), &job(true), true).unwrap();
        let p = provider(&server, partners.clone());
        *server.fronted.lock().unwrap() = Some(("/history", Answer::Status(404, "no tunnel here".into())));
        let context = crate::SubmitContext::new().with_charge(true);
        let error = block_on(p.submit_with_delivery(&job(true), &context)).unwrap_err();
        assert!(error.kind == ErrorKind::Network && context.bills_again(), "{partners:?}: {error}");
        *server.fronted.lock().unwrap() = None;
        let again = submit(&p, &job(true), true).unwrap();
        assert_eq!((again.remote_id == first.remote_id, marked(&again.data)), (true, true), "{partners:?}");
        assert_eq!(server.prompts().len(), 1, "{partners:?}");
    }
}

/// ComfyUI writes a prompt's workflow, and all of `extra_data.extra_pnginfo`, into the pictures it
/// saves, but nothing else of `extra_data` (checked against ComfyUI 0.49.3). So the key is in none
/// of the parts that end up in a picture.
#[test]
fn the_key_is_never_in_what_comfyui_writes_into_pictures() {
    let server = Server::new(Answer::Queued, true, None);
    submit(&provider(&server, with_key()), &job(true), true).unwrap();
    let mut body = server.prompts()[0].0.clone();
    assert_eq!(body["extra_data"].as_object_mut().unwrap().remove(KEY_FIELD), Some(json!(KEY)));
    assert!(body["extra_data"].get("extra_pnginfo").is_none(), "{body}");
    assert!(!body.to_string().contains("comfyui-fixture"), "{body}");
}

/// Some servers list the key in their queue, which an error page can quote.
#[test]
fn an_error_while_following_or_cancelling_never_shows_the_key() {
    let server = Server::new(Answer::Queued, true, None);
    let p = provider(&server, with_key());
    let handle = submit(&p, &job(true), true).unwrap();
    // The second is cut off inside the key.
    for body in [format!("queue entry {KEY}"), format!("{}{KEY}", "x".repeat(280))] {
        let page = Answer::Status(500, body);
        server.fail_lookups(&[page.clone(), page]);
        for error in [block_on(p.poll(&handle)).unwrap_err(), block_on(p.cancel(&handle)).unwrap_err()] {
            assert!(error.is_transient() && !error.message.contains("comfyui-fix"), "{error}");
        }
    }
}

#[test]
fn a_redirect_or_refusal_queues_nothing_and_never_shows_the_key() {
    let server = Server::new(Answer::Status(307, String::new()), false, None);
    let error = submit(&provider(&server, with_key()), &job(true), true).unwrap_err();
    assert!(error.message.contains("Comfy key isn't sent on") && !error.is_transient(), "{error}");
    assert_eq!(server.prompts().len(), 1);

    let escaped = KEY.replace('/', "\\/");
    for body in [
        format!(r#"{{"error": {{"type": "x", "message": "bad key {escaped}", "details": "{KEY}"}}, "node_errors": {{}}}}"#),
        format!("{}{KEY} was refused", "x".repeat(280)),
    ] {
        let server = Server::new(Answer::Status(400, body), false, None);
        let error = submit(&provider(&server, with_key()), &job(true), true).unwrap_err();
        assert!(!error.message.contains("comfyui-fix"), "not even its start: {error}");
    }
}

/// The history entry of a prompt that failed at its partner node with `message`.
fn failed(message: &str) -> Value {
    let detail = json!({"node_id": "1", "node_type": "PartnerImage", "exception_message": message, "exception_type": "RuntimeError"});
    json!({"outputs": {}, "status": {"status_str": "error", "completed": false, "messages": [["execution_error", detail]]}})
}

#[test]
fn a_failed_partner_run_is_not_run_again_by_itself() {
    let outcome = |partners: PartnerNodes, message: &str| {
        let server = Server::new(Answer::Queued, true, Some(failed(message)));
        let p = provider(&server, partners);
        let handle = submit(&p, &job(true), true).unwrap();
        // Handles are saved with the project: the key must not be in them.
        assert!(!format!("{handle:?}").contains(KEY) && !handle.data.to_string().contains(KEY));
        let JobProgress::Failed(error) = block_on(p.poll(&handle)).unwrap() else { panic!("it failed") };
        error
    };
    let memory = "CUDA out of memory";
    let error = outcome(with_key(), memory);
    assert_eq!(error.kind, ErrorKind::JobFailed, "{error}");
    assert!(error.message.contains(memory) && error.message.contains("may have spent comfy.org credits"), "{error}");
    assert!(!outcome(with_key(), &format!("401 for {KEY}")).message.contains(KEY));

    // Without NodeCraft's key the person is told how to pay. The server may have paid with a key of
    // its own, so that isn't run again either.
    let error = outcome(PartnerNodes::Off, "Unauthorized");
    assert!(error.message.contains("Unauthorized") && error.message.contains("Send my Comfy key for partner nodes"), "{error}");
    let error = outcome(PartnerNodes::Off, memory);
    assert!(!error.is_transient() && error.message.contains("may have spent comfy.org credits"), "{error}");
}

/// A server can pay for partner nodes with a key of its own. What NodeCraft does about a paid prompt
/// doesn't depend on whose key paid.
#[test]
fn a_prompt_the_server_pays_for_itself_is_followed_as_paid() {
    let server = Server::new(Answer::Queued, false, Some(succeeded()));
    let p = provider(&server, PartnerNodes::Off);
    let handle = submit(&p, &job(true), true).unwrap();
    assert!(marked(&handle.data) && p.may_bill_again(&handle));
    *server.fronted.lock().unwrap() = Some(("/queue", Answer::Status(404, "no tunnel here".into())));
    assert_eq!(block_on(p.poll(&handle)).unwrap_err().kind, ErrorKind::Network, "a page doesn't end it");
    *server.fronted.lock().unwrap() = None;
    assert!(matches!(block_on(p.poll(&handle)).unwrap(), JobProgress::Done(_)));

    // Its answer was lost: it is looked up, not sent again.
    let server = Server::new(Answer::Lost, true, None);
    assert!(marked(&submit(&provider(&server, PartnerNodes::Off), &job(true), true).unwrap().data));
    let server = Server::new(Answer::Lost, false, None);
    let error = submit(&provider(&server, PartnerNodes::Off), &job(true), true).unwrap_err();
    assert!(!error.is_transient() && error.message.contains("may still run and spend comfy.org credits"), "{error}");
    assert_eq!(server.prompts().len(), 1);

    // The server's own nodes are free, whatever the run was quoted at.
    let server = Server::new(Answer::Queued, true, None);
    assert!(!marked(&submit(&provider(&server, PartnerNodes::Off), &job(false), true).unwrap().data));
}

/// Submitting again a job the server already has follows it, and still counts it as paid.
#[test]
fn a_prompt_the_server_already_has_is_followed_as_paid() {
    let server = Server::new(Answer::Queued, true, None);
    let p = provider(&server, with_key());
    let first = submit(&p, &job(true), true).unwrap();
    let again = submit(&p, &job(true), true).unwrap();
    assert_eq!((first.remote_id == again.remote_id, marked(&again.data), server.prompts().len()), (true, true, 1));
}

/// Time that passes only while something waits.
struct Skipping(std::sync::atomic::AtomicU64);
impl crate::Clock for Skipping {
    fn sleep(&self, ms: u64) -> BoxFuture<'static, ()> {
        self.0.fetch_add(ms, std::sync::atomic::Ordering::SeqCst);
        Box::pin(async {})
    }
    fn now_ms(&self) -> u64 {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}
struct Never;
impl crate::CancelSignal for Never {
    fn is_cancelled(&self) -> bool {
        false
    }
    fn cancelled(&self) -> BoxFuture<'_, ()> {
        Box::pin(futures::future::pending())
    }
}

/// Stopped from the start.
struct Pressed;
impl crate::CancelSignal for Pressed {
    fn is_cancelled(&self) -> bool {
        true
    }
    fn cancelled(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

/// Only ComfyUI's own verdict on a workflow, or never having sent one, proves that nothing was
/// spent. Anything else may have been, and sending it again may spend it again.
#[test]
fn what_a_failed_partner_run_says_about_its_cost() {
    let verdict = r#"{"error": {"type": "prompt_outputs_failed_validation", "message": "bad", "details": ""}, "node_errors": {}}"#;
    // The server, its key, and whether the run may have cost something.
    let cases = [
        (Answer::Queued, PartnerNodes::Unavailable("no Comfy key is stored".into()), false),
        (Answer::Status(400, verdict.into()), with_key(), false),
        (Answer::Status(400, "<html>bad request</html>".into()), with_key(), true),
        (Answer::Status(500, verdict.into()), with_key(), true),
        (Answer::Status(307, String::new()), with_key(), true),
        (Answer::Lost, with_key(), true),
    ];
    let fails = |server: &Arc<Server>, partners, workflow: ProviderJob, charged| {
        let limits = crate::RunLimits { charged, ..Default::default() };
        block_on(crate::run_to_completion(&provider(server, partners), &workflow, &Never, &Skipping(0.into()), limits, |_| {})).unwrap_err()
    };
    for (answer, partners, may_cost) in cases {
        let failure = fails(&Server::new(answer, false, None), partners, job(true), true);
        // Whatever this attempt cost, an earlier one under its key isn't free to ask for again.
        assert_eq!((failure.uncertain, failure.bills_again, failure.handle.is_some()), (may_cost, true, false), "{failure:?}");
    }
    // Taken, then forgotten.
    let failure = fails(&Server::new(Answer::Queued, false, None), with_key(), job(true), true);
    assert!(failure.handle.is_some() && failure.bills_again && failure.unfinished().is_none(), "{failure:?}");
    // The server's own nodes cost nothing, however often they run.
    let failure = fails(&Server::new(Answer::Lost, false, None), with_key(), job(false), false);
    assert!(failure.uncertain && !failure.bills_again, "{failure:?}");
}
