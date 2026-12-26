//! Several LiteLLM keys (#1282): whose key goes where, what is offered, and the key a card gets.
use super::*;
use crate::named_keys::{NamedKey, asked};
use crate::provider_setup::slot_for;
use crate::run_cmds::{BudgetState, UsageSnapshot};
use nodecraft_exec::cost::{Budgets, Charge, UsageEntry, UsageLog};
use nodecraft_graph::{Canvas, Change, Node, Project};
use nodecraft_providers::ErrorKind as Wrong;
use nodecraft_types::{CanvasId, Currency, Money, NodeId, ProjectId};

const C: CanvasId = CanvasId::from_bytes([1; 16]);
const CARD: NodeId = NodeId::from_bytes([2; 16]);
const MAIN: &str = "https://main.example";
const STUDIO: &str = "https://studio.example";
const LAB: &str = "https://lab.example";

/// A server's models as (name, mode), or the status it refuses with.
type Lists = Vec<(&'static str, Result<Vec<(String, &'static str)>, u16>)>;

/// Several servers. Notes which key each was asked with.
#[derive(Default)]
struct Net {
    lists: Lists,
    asked: Mutex<Vec<(String, String)>>,
}

impl Http for Net {
    fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        panic!("a redirect could carry the key elsewhere")
    }
    fn send_no_redirect(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        let key = request.headers.iter().find(|(name, _)| name == "Authorization").map(|(_, value)| value.trim_start_matches("Bearer ").to_owned());
        let host = request.url.split('/').take(3).collect::<Vec<_>>().join("/");
        self.asked.lock().unwrap().push((host.clone(), key.unwrap_or_default()));
        let reply = self.lists.iter().find(|(server, _)| *server == host).map(|(_, list)| list.clone());
        Box::pin(async move {
            let (status, body) = match reply {
                None => return Err(ProviderError::new(Wrong::Network, "connection refused")),
                Some(Err(status)) => (status, json!({})),
                Some(Ok(models)) if request.url.ends_with("/v1/models") => {
                    (200, json!({"data": models.iter().map(|(id, _)| json!({"id": id})).collect::<Vec<_>>()}))
                }
                Some(Ok(models)) => {
                    (200, json!({"data": models.iter().map(|(name, mode)| json!({"model_name": name, "model_info": {"mode": mode}})).collect::<Vec<_>>()}))
                }
            };
            Ok(HttpResponse { status, headers: Vec::new(), body: serde_json::to_vec(&body).unwrap() })
        })
    }
}

const IMAGE: &str = "image_generation";
const CHAT: &str = "chat";

fn list(models: &[(&str, &'static str)]) -> Result<Vec<(String, &'static str)>, u16> {
    Ok(models.iter().map(|(name, mode)| ((*name).to_owned(), *mode)).collect())
}

/// Settings with a main server, if any, and named LiteLLM keys.
fn with(main: Option<&str>, named: &[(&str, Option<&str>)]) -> ProviderSettings {
    let keys = named.iter().map(|(name, url)| NamedKey { provider: "litellm".into(), name: (*name).into(), url: url.map(Into::into) }).collect();
    ProviderSettings { litellm_url: main.map(Into::into), keys, ..Default::default() }
}

/// A keychain with `sk-<name>` for the main key and each of these names.
fn store(names: &[&str]) -> MemoryStore {
    let store = MemoryStore::default();
    for name in names {
        let account = if *name == "main" { "litellm".to_owned() } else { format!("litellm:key:{name}") };
        store.set(&Account::new(&account).unwrap(), &Secret::new(&format!("sk-{name}-fixture")).unwrap()).unwrap();
    }
    store
}

fn read_all(settings: &ProviderSettings, keys: &MemoryStore, lists: Lists) -> (Fetched, Vec<(String, String)>) {
    let net = Arc::new(Net { lists, asked: Mutex::default() });
    let fetched = block_on(fetch(&HostEnv { keys, http: net.clone(), settings, now_ms: Arc::new(|| 0), progress: None }));
    let mut asked = std::mem::take(&mut *net.asked.lock().unwrap());
    asked.sort();
    asked.dedup();
    (fetched, asked)
}

fn went(host: &str, name: &str) -> (String, String) {
    (host.to_owned(), format!("sk-{name}-fixture"))
}

/// A session with an empty canvas, that has read these.
fn session_of(settings: &ProviderSettings, keys: &[&str], lists: Lists) -> (Session, Report) {
    let mut project = Project::new(ProjectId::from_bytes([7; 16]), "P").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let mut session = Session::new(project).unwrap();
    session.swap_resource(Some(BudgetState { budgets: Default::default(), spent: Default::default() }));
    session.swap_resource(Some(UsageSnapshot(Arc::default())));
    session.register_run_host(|_| panic!("nothing runs here")).unwrap();
    let report = finish(&mut session, 1, read_all(settings, &store(keys), lists).0);
    (session, report)
}

/// `studio-paint` at the named key's server only, `both-paint` at both.
fn two() -> (Session, Report) {
    let lists = vec![(MAIN, list(&[("both-paint", IMAGE), ("writer", CHAT)])), (STUDIO, list(&[("studio-paint", IMAGE), ("both-paint", IMAGE)]))];
    session_of(&with(Some(MAIN), &[("studio", Some(STUDIO))]), &["main", "studio"], lists)
}

fn offered(session: &Session, kind: &str) -> Vec<String> {
    let catalog = session.generation_catalog().unwrap();
    catalog.models(kind).filter_map(|model| model.id.strip_prefix("litellm.").map(str::to_owned)).collect()
}

fn image(session: &Session, id: NodeId, model: Option<&str>) -> Node {
    let mut params: BTreeMap<String, nodecraft_types::Value> = [("prompt".to_owned(), nodecraft_types::Value::Text("A pier".into()))].into();
    params.extend(model.map(|model| ("model".to_owned(), nodecraft_types::Value::Text(model.into()))));
    session.kinds().get(KIND).unwrap().instantiate_instance(id, Default::default(), &params).unwrap()
}

fn add(session: &mut Session, id: NodeId, model: Option<&str>) {
    let node = image(session, id, model);
    session.dispatch("node.add", &json!({"canvas": C, "node": node})).unwrap();
}

fn node(session: &Session, id: NodeId) -> &Node {
    session.document().canvases().get(&C).unwrap().nodes().get(&id).unwrap()
}

fn key_of(session: &Session, id: NodeId) -> Option<String> {
    asked(litellm_images::ID, node(session, id))
}

/// As the picker, the CLI and MCP change a model.
fn choose(session: &mut Session, ids: &[NodeId], model: &str) {
    let mut change = json!({"canvas": C, "nodes": ids, "model": model});
    let preview = session.dispatch("node.model_preview", &change).unwrap();
    change["expected_revision"] = json!(session.revision());
    change["preview_binding"] = preview["binding"].clone();
    session.dispatch("node.set_model", &change).unwrap();
}

fn blocked(session: &mut Session, id: NodeId) -> String {
    let quote = session.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": [id]})).unwrap();
    assert_eq!(quote["allowed"], false, "{quote}");
    quote["blocked"].as_array().unwrap().iter().filter_map(Value::as_str).collect::<Vec<_>>().join("; ")
}

#[test]
fn each_key_is_sent_to_its_own_server_only() {
    let settings = with(Some(MAIN), &[("studio", Some(STUDIO)), ("second", None), ("open", Some("http://open.example")), ("lost", Some(LAB))]);
    let keys = store(&["main", "studio", "second", "open"]);
    let lists = || vec![(MAIN, list(&[("a-paint", IMAGE)])), (STUDIO, list(&[("b-paint", IMAGE)])), (LAB, list(&[("c-paint", IMAGE)]))];
    let (fetched, asked) = read_all(&settings, &keys, lists());
    // A blank address is the main server's. The key for http:// stays home; the one not in the keychain asks nobody.
    assert_eq!(asked, [went(MAIN, "main"), went(MAIN, "second"), went(STUDIO, "studio")]);
    let why = |name: &str| match &fetched.read.iter().find(|read| read.source.key.as_deref() == Some(name)).unwrap().listing {
        Listing::Failed(error) => error.message.clone(),
        other => panic!("{other:?}"),
    };
    assert!(why("open").contains("https://") && why("lost").contains("isn't in the keychain"), "{} {}", why("open"), why("lost"));

    // Without a main server a key with no address has nowhere to go, also not with the main key.
    let (fetched, asked) = read_all(&with(None, &[("second", None)]), &keys, lists());
    assert!(asked.is_empty() && matches!(&fetched.read[0].listing, Listing::Failed(error) if error.message.contains("no address")), "{fetched:?}");
    assert!(!format!("{fetched:?}").contains("sk-"));
}

#[test]
fn a_named_key_alone_offers_its_models_under_their_kinds() {
    let settings = with(None, &[("studio", Some(STUDIO))]);
    assert!(is_set_up(&settings) && !is_set_up(&with(None, &[("studio", None)])) && !is_set_up(&with(None, &[])));
    let (mut session, report) = session_of(&settings, &["studio"], vec![(STUDIO, list(&[("studio-paint", IMAGE), ("writer", CHAT), ("sorter", "embedding")]))]);
    assert_eq!((offered(&session, KIND), offered(&session, TEXT_KIND)), (vec!["studio-paint".to_owned()], vec!["writer".to_owned()]));
    assert_eq!(report.summary(), "LiteLLM: 1 text and 1 image models; 1 of other kinds aren't offered");
    let status = session.dispatch("models.catalog_status", &json!({})).unwrap();
    let source = json!({"key": "studio", "text": 1, "image": 1, "skipped": 1, "guessed": 0, "pending": false, "error": null});
    assert_eq!(status["last"]["pending"], false);
    assert_eq!((&status["last"]["sources"], &status["last"]["configured"], &status["last"]["image"]), (&json!([source]), &json!(true), &json!(1)));
    let (_, none) = session_of(&with(None, &[]), &[], Vec::new());
    assert_eq!(none.summary(), "No LiteLLM server is set up; add its address in API keys.");
}

#[test]
fn a_model_of_two_servers_is_offered_once_with_both_keys() {
    let (session, report) = two();
    assert_eq!(offered(&session, KIND).len(), 2);
    let offers = &session.resource::<Listed>().unwrap().offers;
    assert_eq!(offers["litellm.both-paint"], [None, Some("studio".into())]);
    assert_eq!(offers["litellm.studio-paint"], [Some("studio".into())]);
    assert_eq!((report.image, report.text, report.sources.iter().map(|source| source.image).collect::<Vec<_>>()), (2, 1, vec![1, 2]));
}

/// The main server decides, then the order in settings; a key that means something else isn't one that offers it.
#[test]
fn servers_that_disagree_go_by_the_main_one_then_by_order() {
    let lists = || vec![(MAIN, list(&[("mixed", CHAT)])), (STUDIO, list(&[("mixed", IMAGE)])), (LAB, list(&[("mixed", CHAT)]))];
    let named = [("studio", Some(STUDIO)), ("lab", Some(LAB))];
    let (session, _) = session_of(&with(Some(MAIN), &named), &["main", "studio", "lab"], lists());
    assert!(offered(&session, KIND).is_empty() && offered(&session, TEXT_KIND) == ["mixed"]);
    assert_eq!(session.resource::<Listed>().unwrap().offers["litellm.mixed"], [None, Some("lab".into())]);
    let (session, _) = session_of(&with(None, &named), &["studio", "lab"], lists());
    assert!(offered(&session, KIND) == ["mixed"] && offered(&session, TEXT_KIND).is_empty());
}

#[test]
fn one_that_fails_hides_no_other_and_keeps_what_it_had() {
    let (settings, names) = (with(Some(MAIN), &[("studio", Some(STUDIO))]), ["main", "studio"]);
    let studio = || list(&[("studio-paint", IMAGE)]);
    let (mut session, report) = session_of(&settings, &names, vec![(MAIN, Err(500)), (STUDIO, studio())]);
    assert_eq!(offered(&session, KIND), ["studio-paint"]);
    assert!(report.error.as_deref().is_some_and(|error| error.starts_with("main key: ") && error.contains("HTTP 500")), "{report:?}");
    assert!(report.summary().starts_with("LiteLLM: 1 image model. Not everything could be read: main key"), "{}", report.summary());

    let again = |lists| read_all(&settings, &store(&names), lists).0;
    let report = finish(&mut session, 2, again(vec![(MAIN, list(&[("main-paint", IMAGE)])), (STUDIO, Err(401))]));
    assert_eq!(offered(&session, KIND), ["main-paint", "studio-paint"], "what the failing one had stays");
    assert_eq!((report.sources[1].error.is_some(), report.sources[1].image, report.sources[0].error.is_some()), (true, 1, false));
    assert!(report.sources[1].summary().contains("refused the key"));

    // Its key goes to another server now, or is gone: so do its models, before anything is read.
    sources_changed(&mut session, &with(Some(MAIN), &[("studio", Some(LAB))]));
    assert_eq!(offered(&session, KIND), ["main-paint"]);
    sources_changed(&mut session, &with(None, &[("studio", Some(LAB))]));
    assert!(offered(&session, KIND).is_empty());
}

/// Servers answer one by one: those that did are offered meanwhile.
#[test]
fn a_slow_server_holds_up_no_other() {
    let settings = with(Some(MAIN), &[("studio", Some(STUDIO))]);
    let (mut fetched, _) = read_all(&settings, &store(&["main", "studio"]), vec![(MAIN, list(&[("x", CHAT)])), (STUDIO, list(&[("studio-paint", IMAGE)]))]);
    fetched.read.retain(|read| read.source.key.is_some());
    let mut session = session();
    let report = finish(&mut session, 1, fetched.clone());
    assert_eq!((offered(&session, KIND), report.sources[0].pending, report.error.clone()), (vec!["studio-paint".to_owned()], true, None));
    assert_eq!((report.sources[0].summary().as_str(), report.pending), ("hasn't answered yet", true));
    let late = |fetched: &Fetched| Fetched::with_rest_failed(&settings, fetched.read.clone(), &Error::new(ErrorKind::Timeout, "too late"));
    let report = finish(&mut session, 1, late(&fetched));
    assert_eq!((report.error.as_deref(), report.pending), (Some("main key: too late"), false));

    // The next request says what it knows, not what the one before found.
    let (all, _) = read_all(&settings, &store(&["main", "studio"]), vec![(MAIN, list(&[("x", CHAT)])), (STUDIO, Err(401))]);
    let part = |main: bool| Fetched { read: all.read.iter().filter(|read| read.source.key.is_none() == main).cloned().collect(), ..all.clone() };
    let early = finish(&mut session, 2, part(true));
    assert_eq!((early.id, early.pending, early.error.clone(), early.sources[0].pending), (2, true, None, false));
    assert_eq!((early.sources[1].pending, early.sources[1].image, early.sources[1].error.clone()), (true, 1, None));
    assert_eq!(early.sources[1].summary(), "1 image model; being read again");
    assert_eq!(session.dispatch("models.catalog_status", &json!({})).unwrap()["last"]["pending"], true);
    let whole = finish(&mut session, 2, part(false));
    assert!(!whole.pending && whole.sources[1].error.as_deref().is_some_and(|error| error.contains("refused the key")), "{whole:?}");
    // One that failed before isn't said to fail while it is asked again.
    let again = finish(&mut session, 3, part(true));
    assert_eq!((again.pending, again.error), (true, None));
}

/// Another window gives the last of many keys a new address while the first servers are waited for.
#[test]
fn a_key_changed_while_others_are_read_isnt_sent_to_the_address_before() {
    struct Changing(Arc<MemoryStore>, Net);
    impl Http for Changing {
        fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
            self.1.send(request)
        }
        fn send_no_redirect(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
            self.0.set(&Account::new("litellm:key:last").unwrap(), &Secret::new("sk-for-the-new-address").unwrap()).unwrap();
            self.1.send_no_redirect(request)
        }
    }
    let names: Vec<String> = (0..AT_ONCE).map(|n| format!("key{n}")).collect();
    let mut named: Vec<(&str, Option<&str>)> = names.iter().map(|name| (name.as_str(), Some(STUDIO))).collect();
    named.push(("last", Some(LAB)));
    let mut stored: Vec<&str> = names.iter().map(String::as_str).collect();
    stored.push("last");
    let keys = Arc::new(store(&stored));
    let lists = vec![(STUDIO, list(&[("a", IMAGE)])), (LAB, list(&[("b", IMAGE)]))];
    let http = Arc::new(Changing(keys.clone(), Net { lists, asked: Mutex::default() }));
    let settings = with(None, &named);
    block_on(fetch(&HostEnv { keys: &*keys, http: http.clone(), settings: &settings, now_ms: Arc::new(|| 0), progress: None }));
    let asked = http.1.asked.lock().unwrap();
    let to_lab: Vec<_> = asked.iter().filter(|(host, _)| host == LAB).collect();
    assert!(!to_lab.is_empty() && to_lab.iter().all(|asked| **asked == went(LAB, "last")), "{to_lab:?}");
}

#[test]
fn the_most_models_offered_holds_for_all_servers_together() {
    let many = |name: &str| Ok((0..500).map(|n| (format!("{name}-{n}"), IMAGE)).collect());
    let lists = vec![(MAIN, many("one")), (STUDIO, many("two"))];
    let (session, report) = session_of(&with(Some(MAIN), &[("studio", Some(STUDIO))]), &["main", "studio"], lists);
    assert!(report.image <= MAX_LISTED && report.image + report.left_out == 1000, "{report:?}");
    let offers = &session.resource::<Listed>().unwrap().offers;
    assert_eq!(offers.len(), offered(&session, KIND).len());
}

#[test]
fn choosing_a_model_records_the_key_that_offers_it_in_one_step() {
    let (mut session, _) = two();
    add(&mut session, CARD, None);
    let before = node(&session, CARD).clone();
    assert_eq!(key_of(&session, CARD), None, "the model a card starts with needs none");
    choose(&mut session, &[CARD], "litellm.studio-paint");
    assert_eq!(key_of(&session, CARD).as_deref(), Some("studio"));
    assert_eq!(slot_for(litellm_images::ID, node(&session, CARD), &ProviderSettings::default()), "litellm-images@studio");
    session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&session, CARD), &before, "one undo takes both back");
    session.dispatch("edit.redo", &json!({})).unwrap();
    assert_eq!(key_of(&session, CARD).as_deref(), Some("studio"));

    // The key that was chosen stays where it offers the next model too; the main one is picked before others.
    choose(&mut session, &[CARD], "litellm.both-paint");
    assert_eq!(key_of(&session, CARD).as_deref(), Some("studio"));
    session.dispatch("provider.key.use", &json!({"canvas": C, "id": CARD, "key": "other"})).unwrap();
    assert_eq!(key_of(&session, CARD).as_deref(), Some("other"), "a choice by hand is never changed");
    choose(&mut session, &[CARD], "litellm.studio-paint");
    assert_eq!(key_of(&session, CARD).as_deref(), Some("studio"));
    session.dispatch("provider.key.use", &json!({"canvas": C, "id": CARD, "key": "other"})).unwrap();
    choose(&mut session, &[CARD], "litellm.both-paint");
    assert_eq!(key_of(&session, CARD), None, "the main key offers it");
}

/// Added, changed on several cards at once, brought with a canvas, and as a copy.
#[test]
fn every_way_a_model_reaches_a_card_records_the_key() {
    let (mut session, _) = two();
    let ids = [NodeId::from_bytes([11; 16]), NodeId::from_bytes([12; 16])];
    add(&mut session, CARD, Some("litellm.studio-paint"));
    assert_eq!(key_of(&session, CARD).as_deref(), Some("studio"));
    for id in ids {
        add(&mut session, id, Some("litellm.both-paint"));
        assert_eq!(key_of(&session, id), None);
    }
    choose(&mut session, &ids, "litellm.studio-paint");
    assert!(ids.iter().all(|id| key_of(&session, *id).as_deref() == Some("studio")));
    session.dispatch("edit.undo", &json!({})).unwrap();
    assert!(ids.iter().all(|id| key_of(&session, *id).is_none()));

    // Not by setting the parameter: that is sent to the command for models, which records the key.
    let model = nodecraft_types::Value::Text("litellm.studio-paint".into());
    let refused = session.dispatch("node.param_set", &json!({"canvas": C, "id": ids[0], "name": "model", "value": model})).unwrap_err();
    assert!(refused.message.contains("node.set_model"), "{}", refused.message);

    // A model that a card starts with, on a canvas that comes whole, as from a template or a file.
    let other = CanvasId::from_bytes([9; 16]);
    let mut project = session.document().clone();
    Change::AddCanvas { canvas: Canvas::new(other, "Brought") }.apply(&mut project).unwrap();
    let card = image(&session, NodeId::from_bytes([14; 16]), Some("litellm.studio-paint"));
    Change::AddNode { canvas: other, node: card.clone() }.apply(&mut project).unwrap();
    let whole = nodecraft_graph::Changeset::new(vec![Change::AddCanvas { canvas: project.canvases().get(&other).unwrap().clone() }]);
    let made = recording(&session.resources, session.document(), &project, &whole).unwrap();
    assert!(
        matches!(made.changes.as_slice(), [Change::AddCanvas { .. }, Change::SetNode { canvas, node }] if *canvas == other && asked(litellm_images::ID, node).as_deref() == Some("studio"))
    );

    // A card that comes with a key, as a copy of one does, keeps it.
    let mut copy = image(&session, NodeId::from_bytes([13; 16]), Some("litellm.studio-paint"));
    copy.config.insert(named_keys::KEY_CONFIG.into(), nodecraft_types::Value::Text("litellm:other".into()));
    session.dispatch("node.add", &json!({"canvas": C, "node": copy})).unwrap();
    assert_eq!(key_of(&session, copy.id).as_deref(), Some("other"));
}

/// Projects from before keep running where they ran, and are told what to do where they can't.
#[test]
fn a_card_whose_key_doesnt_offer_its_model_is_refused_with_the_keys_that_do() {
    let (mut session, _) = two();
    add(&mut session, CARD, Some("litellm.studio-paint"));
    session.dispatch("provider.key.use", &json!({"canvas": C, "id": CARD, "key": null})).unwrap();
    let says = blocked(&mut session, CARD);
    assert!(says.contains("your main LiteLLM server doesn't offer “studio-paint”. Choose “studio” in the card's menu, under API key"), "{says}");
    let mut run = json!({"canvas": C, "mode": "selected", "nodes": [CARD]});
    let quote = session.dispatch("run.quote", &run).unwrap();
    run["accept"] = json!({"token": quote["token"], "amounts": {}, "partial": true, "unpriced_jobs": 1});
    let start = session.dispatch("run.start", &run).unwrap_err();
    assert!(start.message.contains("Choose “studio”"), "{}", start.message);
    let nodes = [CARD].into();
    let host = check_keys(&session, C, &nodes).unwrap_err();
    assert!(host.message.starts_with("nothing was sent: ") && host.message.contains("Choose “studio”"), "{}", host.message);
    assert_eq!(key_of(&session, CARD), None, "and nothing is chosen for it");
    session.dispatch("provider.key.use", &json!({"canvas": C, "id": CARD, "key": "studio"})).unwrap();
    assert!(check_keys(&session, C, &nodes).is_ok());

    // Without a main server the card isn't told to set one up.
    let (mut session, _) = session_of(&with(None, &[("studio", Some(STUDIO))]), &["studio"], vec![(STUDIO, list(&[("studio-paint", IMAGE)]))]);
    add(&mut session, CARD, Some("litellm.studio-paint"));
    session.dispatch("provider.key.use", &json!({"canvas": C, "id": CARD, "key": null})).unwrap();
    let says = blocked(&mut session, CARD);
    assert!(says.contains("no main LiteLLM server is set up") && says.contains("Choose “studio”"), "{says}");
}

/// A published version holds no key, so its cards run on the main one; what to do says so.
#[test]
fn a_technique_carries_no_key_and_says_how_to_run() {
    let (mut session, _) = two();
    add(&mut session, CARD, Some("litellm.studio-paint"));
    let mut draft = session.dispatch("technique.draft", &json!({"canvas": C, "nodes": [CARD]})).unwrap()["draft"].clone();
    let (version, placed) = (CanvasId::from_bytes([30; 16]), NodeId::from_bytes([31; 16]));
    draft["technique"] = json!("30303030303030303030303030303030");
    draft["published"] = json!(version);
    draft["seed"] = json!(NodeId::from_bytes([40; 16]));
    session.dispatch("technique.publish", &draft).unwrap();
    let inside = session.document().canvases().get(&version).unwrap();
    assert!(inside.nodes().values().all(|node| !node.config.contains_key(named_keys::KEY_CONFIG)));
    session.dispatch("technique.place", &json!({"canvas": C, "version": version, "id": placed, "pos": {"x": 900.0, "y": 0.0}})).unwrap();
    let says = blocked(&mut session, placed);
    assert!(says.contains("make the server of the key “studio” the main one, or detach the Technique"), "{says}");
    assert!(check_keys(&session, C, &[placed].into()).is_ok(), "the host names the cards inside");

    let detached = session.dispatch("technique.detach", &json!({"canvas": C, "node": placed, "seed": NodeId::from_bytes([60; 16])})).unwrap();
    let ids: Vec<NodeId> = serde_json::from_value(detached["nodes"].clone()).unwrap();
    let cards: Vec<_> = ids.iter().filter(|id| node(&session, **id).kind == KIND).collect();
    assert!(!cards.is_empty() && cards.iter().all(|id| key_of(&session, **id).as_deref() == Some("studio")));
}

/// What is offered while the main server hasn't answered can be run whatever it answers.
#[test]
fn a_model_chosen_before_the_main_server_answers_runs_on_the_key_known_to_offer_it() {
    for main in ["studio-paint", "main-paint"] {
        chosen_early(main);
    }
}

fn chosen_early(main: &str) {
    let settings = with(Some(MAIN), &[("studio", Some(STUDIO))]);
    let lists = vec![(MAIN, list(&[(main, IMAGE)])), (STUDIO, list(&[("studio-paint", IMAGE)]))];
    let (all, _) = read_all(&settings, &store(&["main", "studio"]), lists);
    let mut early = all.clone();
    early.read.retain(|read| read.source.key.is_some());
    let (mut session, _) = two();
    session.swap_resource::<Listed>(None);
    finish(&mut session, 1, early);
    add(&mut session, CARD, None);
    choose(&mut session, &[CARD], "litellm.studio-paint");
    assert_eq!(key_of(&session, CARD).as_deref(), Some("studio"));

    // A pasted card from before is on the main key and stays there, with no other card like it here.
    let old = NodeId::from_bytes([3; 16]);
    add(&mut session, old, Some("litellm.studio-paint"));
    assert_eq!(key_of(&session, old), None);
    let says = blocked(&mut session, old);
    assert!(says.contains("hasn't said yet"), "{says}");
    let copy = NodeId::from_bytes([4; 16]);
    add(&mut session, copy, Some("litellm.studio-paint"));
    assert_eq!(key_of(&session, copy), None);

    finish(&mut session, 1, all);
    assert!(check_keys(&session, C, &[CARD].into()).is_ok());
    assert_eq!(check_keys(&session, C, &[old, copy].into()).is_ok(), main == "studio-paint");
}

/// A key chosen by hand says who pays. It stays on a card that is cut and pasted, or that comes from another
/// project, with no other card left to tell it by: the run is refused, and doesn't go to another account.
#[test]
fn a_pasted_card_keeps_the_key_it_had() {
    let named = [("studio", Some(STUDIO)), ("lab", Some(LAB))];
    let lists = vec![(MAIN, list(&[("main-paint", IMAGE)])), (STUDIO, list(&[("studio-paint", IMAGE)])), (LAB, list(&[("lab-paint", IMAGE)]))];
    let (mut session, _) = session_of(&with(Some(MAIN), &named), &["main", "studio", "lab"], lists.clone());
    add(&mut session, CARD, Some("litellm.studio-paint"));
    session.dispatch("provider.key.use", &json!({"canvas": C, "id": CARD, "key": "lab"})).unwrap();
    let mut card = node(&session, CARD).clone();
    card.id = NodeId::from_bytes([60; 16]);
    session.dispatch("node.remove", &json!({"canvas": C, "id": CARD})).unwrap();

    let (mut elsewhere, _) = session_of(&with(Some(MAIN), &named), &["main", "studio", "lab"], lists);
    for session in [&mut session, &mut elsewhere] {
        assert!(session.document().canvases()[&C].nodes().is_empty());
        session.dispatch("canvas.paste", &json!({"canvas": C, "nodes": [card]})).unwrap();
        assert_eq!(key_of(session, card.id).as_deref(), Some("lab"));
        let says = blocked(session, card.id);
        assert!(says.contains("your LiteLLM key “lab” doesn't offer “studio-paint”"), "{says}");
    }
}

/// New rows copy the row before them, with its key, and may then get another model.
#[test]
fn rows_of_a_table_get_the_keys_of_their_own_models() {
    let named = [("studio", Some(STUDIO)), ("lab", Some(LAB))];
    let lists = vec![
        (MAIN, list(&[("main-paint", IMAGE)])),
        (STUDIO, list(&[("studio-paint", IMAGE), ("both-paint", IMAGE)])),
        (LAB, list(&[("lab-paint", IMAGE), ("both-paint", IMAGE)])),
    ];
    let (mut session, _) = session_of(&with(Some(MAIN), &named), &["main", "studio", "lab"], lists);
    let sheet = CanvasId::from_bytes([50; 16]);
    session.dispatch("sheet.create", &json!({"canvas": sheet, "title": "Shots"})).unwrap();
    let import = |session: &mut Session, seed: u8, models: &[&str]| -> Vec<NodeId> {
        let rows: Vec<_> = models.iter().map(|model| json!(["A pier", model])).collect();
        let params = json!({"canvas": sheet, "seed": NodeId::from_bytes([seed; 16]), "columns": [{"to": "prompt"}, {"to": "model"}], "rows": rows});
        serde_json::from_value(session.dispatch("sheet.rows_import", &params).unwrap()["rows"].clone()).unwrap()
    };
    let key = |session: &Session, id: &NodeId| asked(litellm_images::ID, session.document().canvases()[&sheet].nodes().get(id).unwrap());
    let first = import(&mut session, 51, &["litellm.lab-paint"]);
    assert_eq!(key(&session, &first[0]).as_deref(), Some("lab"));
    let rows = import(&mut session, 52, &["litellm.main-paint", "litellm.studio-paint", "litellm.both-paint", ""]);
    let keys: Vec<_> = rows.iter().map(|id| key(&session, id)).collect();
    assert_eq!(keys, [None, Some("studio".into()), Some("lab".into()), Some("lab".into())], "a key that offers the model stays");
    assert!(check_keys(&session, sheet, &rows.iter().copied().collect()).is_ok());

    // A row whose key was changed by hand keeps it in copies, and says what can be done on a sheet.
    session.dispatch("provider.key.use", &json!({"canvas": sheet, "id": rows[3], "key": "studio"})).unwrap();
    let copies = import(&mut session, 53, &[""]);
    assert_eq!(key(&session, &copies[0]).as_deref(), Some("studio"));
    let says = check_keys(&session, sheet, &copies.iter().copied().collect()).unwrap_err().message;
    assert!(says.contains("give it another model and then this one again to run it on “lab”"), "{says}");
}

/// Jobs of a card that got its key with its model are found again after a restart, at the server they went to.
#[test]
fn a_restart_finds_the_key_a_card_was_given() {
    use crate::provider_setup::{ProviderSetup, Readiness, make};
    let (mut session, _) = two();
    add(&mut session, CARD, Some("litellm.studio-paint"));
    let (settings, keys) = (with(Some(MAIN), &[("studio", Some(STUDIO))]), store(&["main", "studio"]));
    let env = HostEnv { keys: &keys, http: Arc::new(Net::default()), settings: &settings, now_ms: Arc::new(|| 0), progress: None };
    let slot = slot_for(litellm_images::ID, node(&session, CARD), &settings);
    let mut setup = ProviderSetup::default();
    assert_eq!(setup.ensure(&slot, |slot| make(slot, &env)), &Readiness::Ready);
    let routing = setup.routing_for([(CARD, slot.as_str())], &settings).unwrap();
    let targets = routing.targets();
    let instance = targets.get(CARD, litellm_images::ID).unwrap().instance().unwrap();
    assert_eq!(named_keys::slot_of_instance(litellm_images::ID, instance, &settings).as_deref(), Some("litellm-images@studio"));
}

/// What a server's entry for an image model says it costs, which decides whose price a card shows.
fn priced(price: f64) -> Listing {
    let mut details = listing::Details::default();
    let info = json!({"data": [{"model_name": "paint", "model_info": {"mode": IMAGE, "output_cost_per_image": price}}]});
    details.add(&serde_json::to_vec(&info).unwrap(), "model_name", Some("model_info")).unwrap();
    Listing::Listed(listing::models(&["paint".to_owned()], &details))
}

/// Stands where an adapter would; it is only ever quoted.
struct Unsent;

impl nodecraft_providers::Provider for Unsent {
    fn id(&self) -> &str {
        litellm_images::ID
    }
    fn submit<'a>(&'a self, _: &'a nodecraft_providers::ProviderJob) -> BoxFuture<'a, Result<nodecraft_providers::Submission, ProviderError>> {
        panic!("nothing runs here")
    }
    fn poll<'a>(&'a self, _: &'a nodecraft_providers::JobHandle) -> BoxFuture<'a, Result<nodecraft_providers::JobProgress, ProviderError>> {
        panic!("nothing runs here")
    }
    fn cancel<'a>(&'a self, _: &'a nodecraft_providers::JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        panic!("nothing runs here")
    }
}

/// Lets the cards on the canvas be quoted.
fn route(session: &mut Session) {
    let mut routing = crate::provider_routing::ProviderRouting::new();
    let provider = routing.bind_default(Arc::new(Unsent)).unwrap();
    routing.select(CARD, litellm_images::ID, provider.target()).unwrap();
    session.set_provider_routing(routing).unwrap();
}

/// The main server lists `paint` at 0.04 USD, the one of the key "studio" at 0.09 USD.
fn at_two_prices() -> Session {
    let (mut session, _) = session_of(&with(Some(MAIN), &[("studio", Some(STUDIO))]), &[], Vec::new());
    let sources = sources(&with(Some(MAIN), &[("studio", Some(STUDIO))]));
    let read = sources.iter().cloned().zip([0.04, 0.09]).map(|(source, price)| Read { source, listing: priced(price) }).collect();
    finish(&mut session, 2, Fetched { sources, read });
    session
}

fn use_key(session: &mut Session, key: &str) {
    session.dispatch("provider.key.use", &json!({"canvas": C, "id": CARD, "key": key})).unwrap();
}

#[test]
fn a_card_has_the_price_of_the_server_its_key_goes_to() {
    let mut session = at_two_prices();
    add(&mut session, CARD, Some("litellm.paint"));
    route(&mut session);
    let on_card = |session: &Session| list_price(session, node(session, CARD)).map(|price| price.lines().collect::<Vec<_>>().join(", "));
    let to_choose =
        |session: &Session| for_cards(session, &[node(session, CARD)]).remove("litellm.paint").map(|price| price.lines().collect::<Vec<_>>().join(", "));
    let quoted = |session: &mut Session| {
        let quote = session.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": [CARD]})).unwrap();
        quote["usual"][0]["listed"]["text"].as_str().map(str::to_owned)
    };
    assert_eq!((on_card(&session).as_deref(), to_choose(&session).as_deref()), (Some("0.04 USD per image"), Some("0.04 USD per image")));
    assert_eq!(quoted(&mut session).as_deref(), Some("0.04 USD per image"));
    use_key(&mut session, "studio");
    assert_eq!((on_card(&session).as_deref(), to_choose(&session).as_deref()), (Some("0.09 USD per image"), Some("0.09 USD per image")));
    assert_eq!(quoted(&mut session).as_deref(), Some("0.09 USD per image"));

    // Cards on both keys have no one price for it.
    let other = NodeId::from_bytes([3; 16]);
    add(&mut session, other, Some("litellm.paint"));
    assert!(for_cards(&session, &[node(&session, CARD), node(&session, other)]).is_empty());
    assert_eq!(for_cards(&session, &[node(&session, other)]).len(), 1);

    // The list for the CLI, MCP and the control channel names the key of each.
    assert_eq!(session.dispatch("models.catalog_status", &json!({})).unwrap().get("prices"), None);
    let all = session.dispatch("models.catalog_status", &json!({"prices": true})).unwrap();
    let said: Vec<_> = all["prices"].as_array().unwrap().iter().map(|one| (one["model"].as_str(), one["key"].as_str(), one["text"].as_str())).collect();
    assert_eq!(said, [(Some("litellm.paint"), None, Some("0.04 USD per image")), (Some("litellm.paint"), Some("studio"), Some("0.09 USD per image"))]);
    assert_eq!(all["prices"][1]["rates"], json!([{"per": "image", "price": {"currency": "USD", "micros": 90_000, "text": "0.09 USD"}}]));
}

/// A card whose key stopped offering its model keeps that key when the model is chosen once more, so the
/// price at another server isn't its price.
#[test]
fn the_model_a_card_has_isnt_shown_at_a_price_it_wont_get() {
    let mut session = at_two_prices();
    add(&mut session, CARD, Some("litellm.paint"));
    use_key(&mut session, "studio");
    let settings = with(Some(MAIN), &[("studio", Some(STUDIO))]);
    let studio = sources(&settings)[1].clone();
    let listing = Listing::Listed(listing::models(&["other".to_owned()], &listing::Details::default()));
    finish(&mut session, 3, Fetched { sources: sources(&settings), read: vec![Read { source: studio, listing }] });
    assert!(list_price(&session, node(&session, CARD)).is_none());
    assert!(!for_cards(&session, &[node(&session, CARD)]).contains_key("litellm.paint"));
    // Any other card would get the key that offers it.
    let other = NodeId::from_bytes([3; 16]);
    let mut card = image(&session, other, None);
    card.config.insert(named_keys::KEY_CONFIG.into(), nodecraft_types::Value::Text("litellm:studio".into()));
    session.dispatch("node.add", &json!({"canvas": C, "node": card})).unwrap();
    assert!(for_cards(&session, &[node(&session, other)]).contains_key("litellm.paint"));
}

/// A card given the model stays on its named key while that server hasn't answered: its price isn't known,
/// and the main server's isn't it.
#[test]
fn a_server_that_lists_no_price_doesnt_get_anothers() {
    let settings = with(Some(MAIN), &[("studio", Some(STUDIO))]);
    let (mut session, _) = session_of(&settings, &[], Vec::new());
    let mut card = image(&session, CARD, Some("litellm.paint"));
    card.config.insert(named_keys::KEY_CONFIG.into(), nodecraft_types::Value::Text("litellm:studio".into()));
    session.dispatch("node.add", &json!({"canvas": C, "node": card})).unwrap();
    let known = |session: &Session| (list_price(session, node(session, CARD)).is_some(), for_cards(session, &[node(session, CARD)]).len());
    let [main, studio] = &sources(&settings)[..] else { panic!() };
    let answer = |session: &mut Session, id, source: &Source, listing| {
        finish(session, id, Fetched { sources: sources(&settings), read: vec![Read { source: source.clone(), listing }] })
    };
    answer(&mut session, 2, main, priced(0.04));
    assert_eq!(known(&session), (false, 0));
    answer(&mut session, 3, studio, priced(0.0));
    assert_eq!(known(&session), (false, 0), "it offers the model, at a price nobody set");
    // The same models at another price are news.
    let before = session.generation_catalog_stamp().unwrap();
    answer(&mut session, 4, studio, priced(0.05));
    assert_eq!(known(&session), (true, 1));
    let after = session.generation_catalog_stamp().unwrap();
    assert!(before != after);
    answer(&mut session, 5, studio, priced(0.05));
    assert!(session.generation_catalog_stamp().unwrap() == after, "the same once more isn't");
}

/// #961 stands: a list price isn't a quote, however well it is known, nor is what the last run cost.
#[test]
fn a_listed_price_doesnt_make_a_step_priced_and_any_cap_blocks_it() {
    let mut session = at_two_prices();
    add(&mut session, CARD, Some("litellm.paint"));
    route(&mut session);
    let mut log = UsageLog::default();
    let charge = UsageEntry {
        at_ms: 5,
        session: "before".into(),
        node: CARD,
        provider: litellm_images::ID.into(),
        instance: None,
        project: Some(session.document().id()),
        model: "litellm.paint".into(),
        cost: Money::new(Currency::USD, 41_200),
        idempotency_key: format!("nodecraft:{}:0", "ab".repeat(16)),
        status: Charge::Actual,
        basis: None,
        quoted: None,
    };
    log.record(charge).unwrap();
    session.swap_resource(Some(UsageSnapshot(Arc::new(log))));
    let mut run = json!({"canvas": C, "mode": "selected", "nodes": [CARD]});

    let quote = session.dispatch("run.quote", &run).unwrap();
    assert_eq!((&quote["complete"], &quote["allowed"], &quote["totals"]), (&json!(false), &json!(true), &json!({})), "{quote}");
    assert!(quote["steps"][0]["price"].is_null() && quote["steps"][0]["unpriced"].is_string(), "{quote}");
    assert_eq!(quote["usual"][0]["listed"]["text"], "0.04 USD per image");
    assert_eq!(quote["usual"][0]["last"], json!({"currency": "USD", "micros": 41_200, "text": "0.0412 USD", "whole": true}));
    // Its price has to be accepted as one nobody knows.
    run["accept"] = json!({"token": quote["token"], "amounts": {"USD": 1_000_000}, "partial": false, "unpriced_jobs": 0});
    assert!(session.dispatch("run.start", &run).is_err());

    let hundred = Some(Money::new(Currency::USD, 100_000_000));
    let budgets = Budgets::default;
    for budgets in [
        Budgets { per_call: hundred, ..budgets() },
        Budgets { session: hundred, ..budgets() },
        Budgets { project: hundred, ..budgets() },
        Budgets { this_project: hundred, ..budgets() },
        Budgets { launch: hundred, ..budgets() },
    ] {
        session.swap_resource(Some(BudgetState { budgets, spent: Default::default() }));
        run.as_object_mut().unwrap().remove("accept");
        let quote = session.dispatch("run.quote", &run).unwrap();
        assert_eq!(quote["allowed"], false, "{quote}");
        assert!(!quote["blocks"].as_array().unwrap().is_empty(), "{quote}");
        run["accept"] = json!({"token": quote["token"], "amounts": {"USD": 100_000_000}, "partial": true, "unpriced_jobs": 1});
        assert!(session.dispatch("run.start", &run).is_err());
    }
}
