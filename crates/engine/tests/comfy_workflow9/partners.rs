//! Partner (paid API) nodes on a server of the person's own, paid for with their Comfy key: a run
//! says its cost is unknown before it spends anything, and spends it at most once. The server is
//! a scripted one; nothing here reaches a paid service.
use super::*;
use nodecraft_providers::comfyui::partner::PartnerNodes;

const KEY: &str = "comfyui-fixture-not-a-real-key";
const PARTNER_INFO: &str = r#"{
  "LoadImage": {"input": {"required": {"image": [["example.png"], {"image_upload": true}]}}, "output": ["IMAGE", "MASK"]},
  "TextToImage": {"input": {"required": {"text": ["STRING", {"multiline": true}], "seed": ["INT", {"min": 0, "max": 4294967295}], "image": ["IMAGE", {}]}}, "output": ["IMAGE"], "api_node": true},
  "SaveImage": {"input": {"required": {"images": ["IMAGE", {}], "filename_prefix": ["STRING", {}]}}, "output": [], "output_node": true}
}"#;

#[derive(PartialEq)]
enum Trouble {
    None,
    /// Each prompt runs out of memory once its partner node is done.
    Memory,
    /// The connection drops once a prompt was taken, and the next read of the queue fails too.
    Outage,
}

/// [`Server`] whose text-to-image node is a partner's.
struct PartnerServer {
    server: Server,
    trouble: Trouble,
    away: std::sync::atomic::AtomicBool,
}
impl PartnerServer {
    fn prompts(&self) -> Vec<serde_json::Value> {
        let requests = self.server.requests.lock().unwrap();
        requests.iter().filter(|r| r.url.ends_with("/prompt")).map(|r| serde_json::from_slice(&r.body).unwrap()).collect()
    }
}
impl Http for PartnerServer {
    fn send(&self, r: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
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

/// Runs `card` on such a server with the key, agreeing to the quote; the quote, what the run
/// reported, and the server.
fn run(card: Card, trouble: Trouble) -> (serde_json::Value, Vec<RunNotice>, Arc<PartnerServer>) {
    let server = Arc::new(PartnerServer { server: Server { requests: Mutex::default(), png: png() }, trouble, away: false.into() });
    let comfy = ComfyProvider::new("http://127.0.0.1:8188", None, "fixture-salt", server.clone(), Arc::new(|| 0))
        .unwrap()
        .with_partner_nodes(PartnerNodes::Key(nodecraft_providers::secrets::Secret::new(KEY).unwrap()));
    let (mut session, mut host) = placed_on(card, comfy, 3);
    let mut request = json!({"canvas":C,"mode":"selected","nodes":[CARD]});
    let quote = session.dispatch("run.quote", &request).unwrap();
    let unpriced = u64::from(quote["complete"] == false);
    request["accept"] = json!({"token":quote["token"],"partial":unpriced > 0,"unpriced_jobs":unpriced,"amounts":{}});
    session.dispatch("run.start", &request).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut notices = Vec::new();
    loop {
        notices.extend(host.pump(&mut session));
        if !host.is_busy() {
            break;
        }
        assert!(Instant::now() < deadline, "the run never finished: {notices:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!format!("{notices:?} {quote}").contains(KEY));
    assert!(!serde_json::to_string(session.document()).unwrap().contains(KEY), "the project never holds the key");
    (quote, notices, server)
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
