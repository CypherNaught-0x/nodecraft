//! Partner (paid API) nodes on a server of the person's own, paid for with their Comfy key: a run
//! says its cost is unknown before it spends anything, and spends it at most once. The server is
//! a scripted one; nothing here reaches a paid service.
use super::*;
use nodecraft_engine::run_journal::MAX_ANSWERS;
use nodecraft_providers::comfyui::partner::PartnerNodes;

const KEY: &str = "comfyui-fixture-not-a-real-key";
const PARTNER_INFO: &str = r#"{
  "LoadImage": {"input": {"required": {"image": [["example.png"], {"image_upload": true}]}}, "output": ["IMAGE", "MASK"]},
  "TextToImage": {"input": {"required": {"text": ["STRING", {"multiline": true}], "seed": ["INT", {"min": 0, "max": 4294967295}], "image": ["IMAGE", {}]}}, "output": ["IMAGE"], "api_node": true},
  "SaveImage": {"input": {"required": {"images": ["IMAGE", {}], "filename_prefix": ["STRING", {}]}}, "output": [], "output_node": true}
}"#;

#[derive(Clone, Copy, PartialEq)]
enum Trouble {
    None,
    /// Each prompt runs out of memory once its partner node is done.
    Memory,
    /// The connection drops once a prompt was taken, and the next read of the queue fails too.
    Outage,
    /// The server takes the first prompt and is restarted, so it doesn't know it any more.
    Restarted,
    /// The connection drops once a prompt was taken, and the server lists it only while it isn't
    /// `away`.
    Unlisted,
    /// Once a prompt was taken, the server can't be reached for this many requests.
    Away(usize),
    /// Once a prompt was taken, this many requests whose path starts so are answered "not found", as
    /// a tunnel does for a server that is away.
    NotFound(&'static str, usize),
    /// The person turned the choice on, but stored no key.
    NoKey,
}

/// What something in front of the server answers at the paths that start with `path`, once a prompt
/// was sent and `after` such requests got through.
#[derive(Clone, Copy)]
struct Front {
    path: &'static str,
    after: usize,
    status: u16,
    body: &'static str,
}

/// [`Server`] whose text-to-image node is a partner's.
struct PartnerServer {
    server: Server,
    trouble: Trouble,
    away: std::sync::atomic::AtomicBool,
    /// Nothing reaches the server.
    down: std::sync::atomic::AtomicBool,
    failed: std::sync::atomic::AtomicUsize,
    front: Mutex<Option<Front>>,
    /// The next download never ends.
    stuck: std::sync::atomic::AtomicBool,
}
impl PartnerServer {
    fn new(trouble: Trouble) -> Arc<Self> {
        let server = Server { requests: Mutex::default(), png: png() };
        let away = (trouble == Trouble::Unlisted).into();
        Arc::new(Self { server, trouble, away, down: false.into(), failed: 0.into(), front: Mutex::default(), stuck: false.into() })
    }
    /// The adapter for it.
    fn with(self: &Arc<Self>, partners: PartnerNodes) -> ComfyProvider {
        ComfyProvider::new("http://127.0.0.1:8188", None, "fixture-salt", self.clone(), Arc::new(|| 0)).unwrap().with_partner_nodes(partners)
    }
    /// Whether something else answers `r`.
    fn fronted(&self, r: &HttpRequest) -> Option<Front> {
        let mut front = self.front.lock().unwrap();
        let hit =
            front.as_mut().filter(|front| r.url.split_once("8188").is_some_and(|(_, path)| path.starts_with(front.path)) && !self.prompts().is_empty())?;
        if hit.after > 0 {
            hit.after -= 1;
            return None;
        }
        Some(*hit)
    }
    fn prompts(&self) -> Vec<serde_json::Value> {
        let requests = self.server.requests.lock().unwrap();
        requests.iter().filter(|r| r.url.ends_with("/prompt")).map(|r| serde_json::from_slice(&r.body).unwrap()).collect()
    }
}
impl Http for PartnerServer {
    fn send(&self, r: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        if self.down.load(std::sync::atomic::Ordering::SeqCst) {
            return Box::pin(async { Err(ProviderError::new(nodecraft_providers::ErrorKind::Network, "the connection was refused")) });
        }
        if let Some(Front { status, body, .. }) = self.fronted(&r) {
            return Box::pin(async move { Ok(HttpResponse { status, headers: vec![], body: body.into() }) });
        }
        if r.url.contains("/view") && self.stuck.swap(false, std::sync::atomic::Ordering::SeqCst) {
            self.server.requests.lock().unwrap().push(r);
            return Box::pin(futures::future::pending());
        }
        let answer = |body: Vec<u8>| Box::pin(async move { Ok(HttpResponse { status: 200, headers: vec![], body }) });
        if r.url.ends_with("/object_info") {
            return answer(PARTNER_INFO.into());
        }
        if self.trouble == Trouble::Outage {
            let sent = r.url.ends_with("/prompt");
            if sent || r.url.ends_with("/queue") && self.away.load(std::sync::atomic::Ordering::SeqCst) {
                self.away.store(sent, std::sync::atomic::Ordering::SeqCst);
                self.server.requests.lock().unwrap().push(r);
                return Box::pin(async { Err(ProviderError::new(nodecraft_providers::ErrorKind::Network, "the connection was closed")) });
            }
        }
        let lost = |after: Option<u64>| {
            let error = ProviderError { retry_after_ms: after, ..ProviderError::new(nodecraft_providers::ErrorKind::Network, "the connection was closed") };
            Box::pin(async move { Err(error) })
        };
        let history = r.url.contains("/history/").then(|| r.url.rsplit('/').next().unwrap_or_default().to_owned());
        match self.trouble {
            Trouble::Restarted => {
                if let Some(id) = &history
                    && self.prompts().iter().position(|sent| sent["prompt_id"] == id.as_str()).is_none_or(|index| index == 0)
                {
                    return answer(b"{}".to_vec());
                }
            }
            Trouble::Unlisted => {
                if r.url.ends_with("/prompt") {
                    self.server.requests.lock().unwrap().push(r);
                    return lost(None);
                }
                if history.is_some() && self.away.load(std::sync::atomic::Ordering::SeqCst) {
                    return answer(b"{}".to_vec());
                }
            }
            Trouble::Away(requests)
                if !r.url.ends_with("/prompt") && !self.prompts().is_empty() && self.failed.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < requests =>
            {
                return lost(Some(1));
            }
            Trouble::NotFound(start, requests)
                if r.url.split_once("8188").is_some_and(|(_, path)| path.starts_with(start))
                    && !self.prompts().is_empty()
                    && self.failed.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < requests =>
            {
                let headers = vec![("retry-after".into(), "0".into())];
                return Box::pin(async move { Ok(HttpResponse { status: 404, headers, body: b"no tunnel here".to_vec() }) });
            }
            _ => {}
        }
        if self.trouble == Trouble::Memory && r.url.contains("/history/") {
            let id = r.url.rsplit('/').next().unwrap_or_default().to_owned();
            if !self.prompts().iter().any(|sent| sent["prompt_id"] == id.as_str()) {
                return answer(b"{}".to_vec());
            }
            let detail = json!({"node_id": "2", "node_type": "SaveImage", "exception_message": "CUDA out of memory", "exception_type": "RuntimeError"});
            let status = json!({"status_str": "error", "completed": false, "messages": [["execution_error", detail]]});
            return answer(serde_json::to_vec(&json!({id: {"outputs": {}, "status": status}})).unwrap());
        }
        self.server.send(r)
    }
    fn send_no_redirect(&self, r: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        self.send(r)
    }
}

/// `card` on such a server with the key, its jobs tried `attempts` times.
fn placed_with(card: Card, trouble: Trouble, attempts: u32) -> (Session, RunHost, Arc<PartnerServer>) {
    let server = PartnerServer::new(trouble);
    let partners = match trouble {
        Trouble::NoKey => PartnerNodes::Unavailable("no Comfy key is stored".into()),
        _ => with_key(),
    };
    let (session, host) = placed_on(card, server.with(partners), attempts);
    (session, host, server)
}

fn with_key() -> PartnerNodes {
    PartnerNodes::Key(nodecraft_providers::secrets::Secret::new(KEY).unwrap())
}

/// Hours pass at once: a sleep takes no time, but the clock says it did.
#[derive(Default)]
struct Hurried(std::sync::atomic::AtomicU64);
impl Runtime for Hurried {
    fn spawn(&self, task: TaskFuture<()>) {
        std::thread::spawn(move || futures::executor::block_on(task));
    }
    fn sleep(&self, ms: u64) -> TaskFuture<()> {
        self.0.fetch_add(ms, std::sync::atomic::Ordering::SeqCst);
        Box::pin(async {})
    }
    fn now_ms(&self) -> u64 {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// A launch on `server` that sees outages through at once.
fn launch(server: &Arc<PartnerServer>, holds: Holds, journal: &MemoryJournal) -> (Session, RunHost) {
    let (session, mut host, binding) = launched(holds, server.with(with_key()), 1, Arc::<Hurried>::default(), Some(journal));
    host.resume(&session, &binding);
    (session, host)
}

/// Quits, and starts again with what was saved.
fn relaunch(server: &Arc<PartnerServer>, session: Session, host: RunHost, journal: &MemoryJournal) -> (Session, RunHost) {
    let project = Box::new(session.document().clone());
    drop((session, host));
    launch(server, Holds::Saved(project), journal)
}

/// Runs `card` on such a server, agreeing to the quote; the quote, what the run reported, and the
/// server.
fn run(card: Card, trouble: Trouble) -> (serde_json::Value, Vec<RunNotice>, Arc<PartnerServer>) {
    let (mut session, mut host, server) = placed_with(card, trouble, 3);
    let (quote, notices) = go(&mut session, &mut host);
    (quote, notices, server)
}

fn go(session: &mut Session, host: &mut RunHost) -> (serde_json::Value, Vec<RunNotice>) {
    let quote = start(session);
    let notices = finish(session, host);
    assert!(!format!("{notices:?} {quote}").contains(KEY));
    assert!(!serde_json::to_string(session.document()).unwrap().contains(KEY), "the project never holds the key");
    (quote, notices)
}

/// Starts the card, agreeing to the quote, which is returned.
fn start(session: &mut Session) -> serde_json::Value {
    let mut request = json!({"canvas":C,"mode":"selected","nodes":[CARD]});
    let quote = session.dispatch("run.quote", &request).unwrap();
    let unpriced = u64::from(quote["complete"] == false);
    request["accept"] = json!({"token":quote["token"],"partial":unpriced > 0,"unpriced_jobs":unpriced,"amounts":{}});
    session.dispatch("run.start", &request).unwrap();
    quote
}

/// What the host reports until nothing is left to do.
fn finish(session: &mut Session, host: &mut RunHost) -> Vec<RunNotice> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut notices = Vec::new();
    loop {
        notices.extend(host.pump(session));
        if !host.is_busy() {
            break;
        }
        assert!(Instant::now() < deadline, "the run never finished: {notices:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
    notices
}

/// How many results the card has.
fn results(session: &Session) -> usize {
    session.document().canvases().get(&C).unwrap().nodes().get(&CARD).unwrap().history.len()
}

fn partner_card() -> Card {
    let mut card = card();
    card.mapping.partners = vec!["TextToImage".into()];
    card
}

fn failure(notices: &[RunNotice]) -> String {
    format!("{:?}", notices.iter().find(|n| matches!(n, RunNotice::Failed { .. })).expect("the run failed"))
}

#[test]
fn a_partner_node_is_paid_for_once_its_cost_was_shown_as_unknown() {
    let (quote, notices, server) = run(partner_card(), Trouble::None);
    assert_eq!(quote["complete"], false, "{quote}");
    assert!(quote["steps"][0]["unpriced"].as_str().is_some_and(|why| why.contains("comfy.org credits")), "{quote}");
    assert!(!notices.iter().any(|n| matches!(n, RunNotice::Failed { .. } | RunNotice::Refused { .. })), "{notices:?}");
    let prompts = server.prompts();
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0]["extra_data"]["api_key_comfy_org"], KEY);
}

/// A card that doesn't name its partner nodes, on a server whose nodes were never read, is
/// quoted as free; the run then stops before it spends anything.
#[test]
fn a_run_quoted_as_free_stops_before_it_spends_credits() {
    let (quote, notices, server) = run(card(), Trouble::None);
    assert_eq!(quote["complete"], true, "{quote}");
    assert!(failure(&notices).contains("quoted as free"), "{notices:?}");
    assert!(server.prompts().is_empty());
}

/// Running out of memory is normally worth another try; not when that would pay twice.
#[test]
fn a_partner_run_that_failed_is_not_tried_again() {
    let (_, notices, server) = run(partner_card(), Trouble::Memory);
    assert!(failure(&notices).contains("may have spent comfy.org credits"), "{notices:?}");
    assert_eq!(server.prompts().len(), 1);
}

/// A paid prompt whose answer was lost is found once the server is back, and its result arrives.
#[test]
fn a_short_outage_does_not_lose_a_paid_result() {
    let (_, notices, server) = run(partner_card(), Trouble::Outage);
    assert!(!notices.iter().any(|n| matches!(n, RunNotice::Failed { .. } | RunNotice::Refused { .. })), "{notices:?}");
    assert!(!server.away.load(std::sync::atomic::Ordering::SeqCst), "the first look at the queue failed");
    assert_eq!(server.prompts().len(), 1);
}

fn is_fine(notices: &[RunNotice]) -> bool {
    !notices.iter().any(|n| matches!(n, RunNotice::Failed { .. } | RunNotice::Refused { .. }))
}

/// Whether the last job counts as possibly charged, which keeps it out of "Retry failed".
fn may_be_charged(session: &mut Session) -> bool {
    let jobs = session.dispatch("run.jobs", &json!({})).unwrap();
    jobs["jobs"].as_array().unwrap().last().unwrap()["may_have_been_charged"].as_bool().unwrap()
}

/// A server only knows a prompt until it is restarted. Its card doesn't promise that running it
/// again is free, and the next run is a purchase of its own, not one hidden under the old key.
#[test]
fn a_paid_prompt_the_server_forgot_is_not_said_to_be_free_to_ask_for_again() {
    let (mut session, mut host, server) = placed_with(partner_card(), Trouble::Restarted, 3);
    let (_, notices) = go(&mut session, &mut host);
    let said = failure(&notices);
    assert!(said.contains("check your Comfy account before you run it again"), "{said}");
    assert!(!said.contains("without paying twice"), "{said}");
    assert!(may_be_charged(&mut session));
    let (_, notices) = go(&mut session, &mut host);
    assert!(is_fine(&notices), "{notices:?}");
    let prompts = server.prompts();
    assert_eq!(prompts.len(), 2);
    assert_ne!(prompts[0]["prompt_id"], prompts[1]["prompt_id"], "bought again under a key, and a charge, of its own");
}

/// A prompt whose answer was lost and that the server didn't list yet is looked for before it is
/// sent again, and the card says what running it again does.
#[test]
fn a_paid_prompt_that_turns_up_later_is_found_by_the_next_run() {
    let (mut session, mut host, server) = placed_with(partner_card(), Trouble::Unlisted, 3);
    let (_, notices) = go(&mut session, &mut host);
    let said = failure(&notices);
    assert!(said.contains("looks for it first") && said.contains("may cost a second time"), "{said}");
    assert!(!said.contains("without paying twice"), "{said}");
    assert!(may_be_charged(&mut session));
    server.away.store(false, std::sync::atomic::Ordering::SeqCst);
    let (_, notices) = go(&mut session, &mut host);
    assert!(is_fine(&notices), "{notices:?}");
    assert_eq!(server.prompts().len(), 1, "found, not bought again");
}

/// A run that can't even ask costs nothing itself, but says no less about the prompt an earlier run
/// lost, which stays there to be found.
#[test]
fn a_run_that_cannot_ask_keeps_the_warning_about_a_lost_paid_prompt() {
    let (mut session, mut host, server) = placed_with(partner_card(), Trouble::Unlisted, 1);
    go(&mut session, &mut host);
    server.down.store(true, std::sync::atomic::Ordering::SeqCst);
    let (_, notices) = go(&mut session, &mut host);
    let said = failure(&notices);
    assert!(said.contains("looks for it first") && said.contains("may cost a second time"), "{said}");
    assert!(!said.contains("without paying twice"), "{said}");
    assert!(may_be_charged(&mut session));
    server.down.store(false, std::sync::atomic::Ordering::SeqCst);
    server.away.store(false, std::sync::atomic::Ordering::SeqCst);
    let (_, notices) = go(&mut session, &mut host);
    assert!(is_fine(&notices), "{notices:?}");
    assert_eq!(server.prompts().len(), 1, "found, not bought again");
}

/// A paid prompt is followed through an outage however many requests fail, though a ComfyUI server
/// that went away is otherwise reported soon.
#[test]
fn a_long_outage_does_not_end_a_paid_prompt() {
    let (mut session, mut host, server) = placed_with(partner_card(), Trouble::Away(12), 1);
    let (_, notices) = go(&mut session, &mut host);
    assert!(is_fine(&notices), "{notices:?}");
    assert!(server.failed.load(std::sync::atomic::Ordering::SeqCst) > 12);
    assert_eq!(server.prompts().len(), 1);
}

/// A tunnel answers "not found" while its server is away, which says nothing about the prompt: it is
/// followed until the server is back.
#[test]
fn a_not_found_page_does_not_end_a_paid_prompt() {
    for path in ["/queue", "/history"] {
        let (mut session, mut host, server) = placed_with(partner_card(), Trouble::NotFound(path, 12), 1);
        let (_, notices) = go(&mut session, &mut host);
        assert!(is_fine(&notices), "{path}: {notices:?}");
        assert!(server.failed.load(std::sync::atomic::Ordering::SeqCst) > 12);
        assert_eq!(server.prompts().len(), 1);
    }
}

/// A paid result whose file can't be fetched for now is kept: the next run fetches it, and buys
/// nothing.
#[test]
fn a_paid_result_whose_file_is_not_found_is_fetched_by_the_next_run() {
    let (mut session, mut host, server) = placed_with(partner_card(), Trouble::NotFound("/view", 6), 1);
    let (_, notices) = go(&mut session, &mut host);
    let said = failure(&notices);
    assert!(said.contains("didn't hand over a file") && said.contains("HTTP 404"), "{said}");
    assert!(may_be_charged(&mut session));
    let (_, notices) = go(&mut session, &mut host);
    assert!(is_fine(&notices), "{notices:?}");
    assert_eq!(server.prompts().len(), 1, "fetched, not bought again");
}

/// What stands in for a server that is away: a sign-in page or JSON with a good status, and a tunnel's
/// own errors. None is an answer about the prompt.
const PAGES: [(u16, &str); 5] = [
    (200, "<html>Sign in to go on</html>"),
    (200, r#"{"error": "sign in first"}"#),
    (404, "no tunnel here"),
    (502, "bad gateway"),
    (530, "the origin is unreachable"),
];

/// However often a paid prompt is asked for while something else answers for its server, by running
/// its card or by starting NodeCraft again, it is kept, and its result arrives once the server is back.
#[test]
fn a_page_in_front_of_the_server_never_uses_up_the_tries_for_a_paid_prompt() {
    for (status, body) in PAGES {
        for path in ["/queue", "/history"] {
            let what = format!("{path}: {status} {body}");
            let (server, journal) = (PartnerServer::new(Trouble::None), MemoryJournal::default());
            *server.front.lock().unwrap() = Some(Front { path, after: 0, status, body });
            let (mut session, mut host) = launch(&server, Holds::New(partner_card()), &journal);
            for run in 0..=MAX_ANSWERS {
                let (_, notices) = go(&mut session, &mut host);
                assert!(failure(&notices).contains("ComfyUI didn't answer at the server's address"), "{what}, run {run}: {notices:?}");
                assert_eq!(server.prompts().len(), 1, "{what}, run {run}: not bought again");
            }
            for again in 0..=MAX_ANSWERS {
                (session, host) = relaunch(&server, session, host, &journal);
                let notices = finish(&mut session, &mut host);
                assert!(failure(&notices).contains("it is followed when NodeCraft next starts"), "{what}, launch {again}: {notices:?}");
            }
            *server.front.lock().unwrap() = None;
            let (_, notices) = go(&mut session, &mut host);
            assert!(is_fine(&notices), "{what}: {notices:?}");
            assert_eq!((server.prompts().len(), results(&session)), (1, 1), "{what}: found, not bought again");
        }
    }
}

/// Stop, pressed while the files of a paid prompt are on their way, comes too late: the result is
/// kept.
#[test]
fn stopping_a_paid_prompt_that_already_finished_keeps_its_result() {
    let (mut session, mut host, server) = placed_with(partner_card(), Trouble::None, 1);
    server.stuck.store(true, std::sync::atomic::Ordering::SeqCst);
    start(&mut session);
    let deadline = Instant::now() + Duration::from_secs(20);
    while !server.server.requests.lock().unwrap().iter().any(|r| r.url.contains("/view")) {
        host.pump(&mut session);
        assert!(Instant::now() < deadline, "the download never began");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(host.stop_card(C, CARD));
    let notices = finish(&mut session, &mut host);
    assert_eq!((results(&session), server.prompts().len()), (1, 1), "{notices:?}");
}

/// The same when it was stopped while its server was away, and finished before NodeCraft could ask
/// again, at the next launch.
#[test]
fn a_paid_prompt_stopped_during_an_outage_keeps_its_result_after_a_restart() {
    let (server, journal) = (PartnerServer::new(Trouble::None), MemoryJournal::default());
    *server.front.lock().unwrap() = Some(Front { path: "/", after: 0, status: 502, body: "bad gateway" });
    let (mut session, mut host, _) = launched(Holds::New(partner_card()), server.with(with_key()), 1, Arc::new(Threads(Instant::now())), Some(&journal));
    start(&mut session);
    let deadline = Instant::now() + Duration::from_secs(20);
    while journal.saved().is_none_or(|saved| saved.submitted.is_empty()) {
        host.pump(&mut session);
        assert!(Instant::now() < deadline, "the prompt was never followed");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(host.stop_card(C, CARD));
    host.pump(&mut session);
    assert!(journal.saved().unwrap().submitted.iter().all(|entry| entry.stopped), "the stop is remembered");
    *server.front.lock().unwrap() = None;
    let project = Box::new(session.document().clone());
    let (mut session, mut host) = launch(&server, Holds::Saved(project), &journal);
    let notices = finish(&mut session, &mut host);
    assert_eq!((results(&session), server.prompts().len()), (1, 1), "{notices:?}");
}

/// The key is removed after a paid prompt's answer was lost. The prompt is still one that may have
/// been paid for: a "not found" page doesn't end it.
#[test]
fn a_paid_prompt_found_again_without_the_key_is_not_lost_to_a_page() {
    for partners in [PartnerNodes::Off, PartnerNodes::Unavailable("no Comfy key is stored".into())] {
        let (server, journal) = (PartnerServer::new(Trouble::Unlisted), MemoryJournal::default());
        let (mut session, mut host) = launch(&server, Holds::New(partner_card()), &journal);
        let (_, notices) = go(&mut session, &mut host);
        assert!(failure(&notices).contains("looks for it first"), "{notices:?}");

        server.away.store(false, std::sync::atomic::Ordering::SeqCst);
        let mut routing = ProviderRouting::new();
        let binding = routing.bind_default(Arc::new(server.with(partners.clone()))).unwrap();
        routing.select(CARD, comfy_workflow::PROVIDER, binding.target()).unwrap();
        session.set_provider_routing(routing).unwrap();
        // Found under its old id, and then the tunnel answers.
        *server.front.lock().unwrap() = Some(Front { path: "/history", after: 1, status: 404, body: "no tunnel here" });
        let (_, notices) = go(&mut session, &mut host);
        assert!(failure(&notices).contains("ComfyUI didn't answer at the server's address"), "{partners:?}: {notices:?}");
        *server.front.lock().unwrap() = None;
        let (_, notices) = go(&mut session, &mut host);
        assert!(is_fine(&notices), "{partners:?}: {notices:?}");
        assert_eq!((server.prompts().len(), results(&session)), (1, 1), "{partners:?}");
    }
}

/// The setting is off, and the server pays for partner nodes with a key of its own. The person agreed
/// to a run of unknown cost, so it is paid for once here too: not again when it runs out of memory,
/// when the answer to its prompt is lost, or when a page stands in for the server.
#[test]
fn a_prompt_paid_for_with_the_servers_own_key_is_not_bought_twice() {
    for trouble in [Trouble::Memory, Trouble::Unlisted, Trouble::NotFound("/queue", 12)] {
        let server = PartnerServer::new(trouble);
        let (mut session, mut host) = placed_on(partner_card(), server.with(PartnerNodes::Off), 3);
        let (quote, notices) = go(&mut session, &mut host);
        assert_eq!(quote["complete"], false, "{quote}");
        assert!(server.prompts().iter().all(|sent| sent["extra_data"].get("api_key_comfy_org").is_none()));
        assert_eq!(server.prompts().len(), 1, "{notices:?}");
        match trouble {
            Trouble::Memory => assert!(failure(&notices).contains("may have spent comfy.org credits"), "{notices:?}"),
            Trouble::Unlisted => {
                assert!(failure(&notices).contains("looks for it first") && may_be_charged(&mut session), "{notices:?}");
                server.away.store(false, std::sync::atomic::Ordering::SeqCst);
                let (_, notices) = go(&mut session, &mut host);
                assert!(is_fine(&notices), "{notices:?}");
                assert_eq!((server.prompts().len(), results(&session)), (1, 1), "found, not bought again");
            }
            _ => assert!(is_fine(&notices) && results(&session) == 1, "{notices:?}"),
        }
    }
}

/// Without a key nothing is sent, so nothing may have been charged.
#[test]
fn a_partner_run_stopped_before_it_was_sent_costs_nothing() {
    let (mut session, mut host, server) = placed_with(partner_card(), Trouble::NoKey, 3);
    let (_, notices) = go(&mut session, &mut host);
    let said = failure(&notices);
    assert!(said.contains("no Comfy key is stored") && !said.contains("may have been charged"), "{said}");
    assert!(!may_be_charged(&mut session));
    assert!(server.prompts().is_empty());
}
