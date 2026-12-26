//! What a LiteLLM server lists its models at (#1284), in the model picker and on a card, beside what
//! the card's last run cost. The servers and the keychain are faked; nothing here runs a model.
use super::*;
use egui::accesskit::Role;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use nodecraft_engine::model_catalogs::{self, Listing};
use nodecraft_engine::named_keys::NamedKey;
use nodecraft_engine::provider_setup::HostEnv;
use nodecraft_engine::run_cmds::{BudgetState, UsageSnapshot};
use nodecraft_engine::secrets::{Account, MemoryStore, Secret, SecretStore};
use nodecraft_engine::settings::ProviderSettings;
use nodecraft_exec::cost::{Charge, UsageEntry, UsageLog};
use nodecraft_graph::{Canvas, Change, Project};
use nodecraft_providers::http::{Http, HttpRequest, HttpResponse};
use nodecraft_providers::{BoxFuture, ProviderError};
use nodecraft_types::{Currency, Money, ProjectId};
use serde_json::Value as Json;

const C: CanvasId = CanvasId::from_bytes([0xd1; 16]);
const CARD: NodeId = NodeId::from_bytes([0xd2; 16]);
const MAIN: &str = "https://main.example";
const STUDIO: &str = "https://studio.example";
const FLARE: &str = "litellm.gpt-image-2.6-flare";
const PAPER: &str = "litellm.paper-lantern";

type Window = Harness<'static, NodeCraftApp>;

/// Two servers that list `paper-lantern` at different prices.
struct Servers;

impl Http for Servers {
    fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        panic!("the key must not follow a redirect")
    }
    fn send_no_redirect(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        let image = |name: &str, prices: Json| {
            let mut info = json!({"mode": "image_generation"});
            info.as_object_mut().unwrap().extend(prices.as_object().unwrap().clone());
            json!({"model_name": name, "model_info": info})
        };
        let models = if request.url.starts_with(STUDIO) {
            vec![image("paper-lantern", json!({"output_cost_per_image": 0.09}))]
        } else {
            vec![
                image("gpt-image-2.6-flare", json!({"input_cost_per_token": 5e-06, "input_cost_per_image_token": 8e-06, "output_cost_per_image_token": 3e-05})),
                image("paper-lantern", json!({"output_cost_per_image": 0.04})),
                image(
                    "glass-harbor-pro",
                    json!({"output_cost_per_image": 0.08, "output_cost_per_image_1K": 0.08, "output_cost_per_image_2K": 0.12, "output_cost_per_image_4K": 0.16}),
                ),
                image("quiet-meadow", json!({"output_cost_per_image": 0})),
                json!({"model_name": "harbor-writer", "model_info": {"mode": "chat", "input_cost_per_token": 2.5e-06, "output_cost_per_token": 1e-05}}),
            ]
        };
        let body = if request.url.ends_with("/v1/models") {
            json!({"data": models.iter().map(|model| json!({"id": model["model_name"]})).collect::<Vec<_>>()})
        } else {
            json!({"data": models})
        };
        Box::pin(async move { Ok(HttpResponse { status: 200, headers: Vec::new(), body: serde_json::to_vec(&body).unwrap() }) })
    }
}

/// An app with an empty canvas that has read the main server's models and those of the key "studio".
fn app() -> NodeCraftApp {
    let keys = MemoryStore::default();
    for account in ["litellm", "litellm:key:studio"] {
        keys.set(&Account::new(account).unwrap(), &Secret::new("sk-list-price-fixture").unwrap()).unwrap();
    }
    let studio = NamedKey { provider: "litellm".into(), name: "studio".into(), url: Some(STUDIO.into()) };
    let settings = ProviderSettings { litellm_url: Some(MAIN.into()), keys: vec![studio], ..Default::default() };
    let env = HostEnv { keys: &keys, http: Arc::new(Servers), settings: &settings, now_ms: Arc::new(|| 0), progress: None };
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let fetched = runtime.block_on(model_catalogs::fetch(&env));
    assert!(fetched.read.iter().all(|read| matches!(read.listing, Listing::Listed(_))));

    let mut project = Project::new(ProjectId::from_bytes([0xd0; 16]), "Lantern studies").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let mut session = Session::new(project).unwrap();
    session.swap_resource(Some(BudgetState { budgets: Default::default(), spent: Default::default() }));
    session.swap_resource(Some(UsageSnapshot(Arc::default())));
    model_catalogs::finish(&mut session, 1, fetched);
    NodeCraftApp::from_session(session, C).unwrap()
}

fn window(app: NodeCraftApp) -> Window {
    let mut h = Harness::builder()
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(160)
        .with_size(Vec2::new(1000.0, 760.0))
        .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    settle(&mut h);
    h
}

/// Long enough for the price of every card in sight.
fn settle(h: &mut Window) {
    h.run_steps(40);
}

fn add(app: &mut NodeCraftApp, id: NodeId, model: &str) {
    let params = [("model".to_owned(), Value::Text(model.into())), ("prompt".to_owned(), Value::Text("A paper lantern over a quiet harbour at dusk".into()))];
    let kind = if model.ends_with("writer") { nodecraft_nodes::generation::TEXT_KIND } else { nodecraft_nodes::generation::KIND };
    let kind = app.session.kinds().get(kind).unwrap();
    let mut node = kind.instantiate_instance(id, Default::default(), &params.into()).unwrap();
    node.pos = nodecraft_graph::Position { x: 320.0, y: 110.0 };
    app.session.dispatch("node.add", &json!({"canvas": C, "node": node})).unwrap();
}

/// A charge of `micros` for job `job` of the run `run` of the card.
fn charge(log: &mut UsageLog, run: u8, job: u32, model: &str, micros: u64) {
    let entry = UsageEntry {
        at_ms: 1_700_000_000_000 + u64::from(run),
        session: "now".into(),
        node: CARD,
        provider: "litellm-images".into(),
        instance: None,
        project: None,
        model: model.into(),
        cost: Money::new(Currency::USD, micros),
        idempotency_key: format!("nodecraft:{}:{job}", format!("{run:02x}").repeat(16)),
        status: Charge::Actual,
        basis: None,
        quoted: None,
    };
    assert!(log.record(entry).unwrap());
}

fn spent(app: &mut NodeCraftApp, charges: &[(u8, u32, &str, u64)]) {
    let mut log = UsageLog::default();
    for (run, job, model, micros) in charges {
        charge(&mut log, *run, *job, model, *micros);
    }
    app.session.swap_resource(Some(UsageSnapshot(Arc::new(log))));
}

fn says(h: &Window, words: &str) -> bool {
    h.query_all_by(|node| [node.label(), node.value()].into_iter().flatten().any(|said| said.contains(words))).next().is_some()
}

fn use_key(h: &mut Window, key: Option<&str>) {
    h.state_mut().session.dispatch("provider.key.use", &json!({"canvas": C, "id": CARD, "key": key})).unwrap();
    settle(h);
}

/// The picker for the card, searched for LiteLLM's models.
fn open_picker(h: &mut Window) {
    let revision = h.state().session.revision();
    h.state_mut().open_model_picker(C, vec![CARD], revision).unwrap();
    settle(h);
    h.event(egui::Event::Text("litellm".into()));
    settle(h);
}

/// What the picker's row of `model` tells a screen reader.
fn row(h: &Window, model: &str) -> String {
    let row = h.get_by_role_and_label(Role::Button, model).accesskit_node();
    [row.value(), row.description()].into_iter().flatten().collect::<Vec<_>>().join(" ")
}

#[test]
fn the_picker_says_what_the_server_lists_and_that_it_is_no_quote() {
    let mut app = app();
    add(&mut app, CARD, FLARE);
    let mut h = window(app);
    open_picker(&mut h);
    assert!(row(&h, "gpt-image-2.6-flare").contains("30.00 USD, listed per 1M image tokens"), "{}", row(&h, "gpt-image-2.6-flare"));
    assert!(row(&h, "paper-lantern").contains("0.04 USD, listed per image"), "{}", row(&h, "paper-lantern"));
    assert!(row(&h, "glass-harbor-pro").contains("From 0.08 USD, listed per image"), "{}", row(&h, "glass-harbor-pro"));
    let nothing_set = row(&h, "quiet-meadow");
    assert!(nothing_set.contains("Usage based") && !nothing_set.contains("Free") && !nothing_set.contains("USD"), "{nothing_set}");
    h.get_by_label("Model details").click();
    settle(&mut h);
    let at = h.get_by_role_and_label(Role::Button, "gpt-image-2.6-flare").rect().center();
    h.hover_at(at);
    h.run_steps(3);
    h.hover_at(at + egui::vec2(3.0, 0.0));
    settle(&mut h);
    assert!(says(&h, "Your LiteLLM server's list price, not a quote:"));
    for rate in ["30.00 USD per 1M image output tokens", "5.00 USD per 1M text input tokens", "8.00 USD per 1M image input tokens"] {
        assert!(says(&h, rate), "{rate}");
    }
}

#[test]
fn a_text_model_has_its_rates_in_and_out_in_the_picker() {
    let mut app = app();
    add(&mut app, CARD, "litellm.harbor-writer");
    let mut h = window(app);
    assert!(says(&h, "List price 2.50 / 10.00 USD per 1M tokens in / out"));
    open_picker(&mut h);
    assert!(row(&h, "harbor-writer").contains("2.50 / 10.00 USD, listed per 1M tokens in / out"), "{}", row(&h, "harbor-writer"));
}

#[test]
fn a_card_says_the_list_price_and_then_what_its_last_run_cost() {
    let mut app = app();
    add(&mut app, CARD, FLARE);
    let mut h = window(app);
    assert!(says(&h, "Price not known"), "neither is the price of the run");
    assert!(says(&h, "List price 30.00 USD per 1M image tokens") && !says(&h, "Last run cost"));
    // Two jobs of one run, after an older one.
    spent(h.state_mut(), &[(6, 0, FLARE, 900_000), (7, 0, FLARE, 41_200), (7, 1, FLARE, 40_000)]);
    settle(&mut h);
    assert!(says(&h, "Last run cost 0.0812 USD") && says(&h, "List price 30.00 USD") && says(&h, "Price not known"));

    // Another model's run says nothing of this one.
    h.state_mut().session.dispatch("node.param_set", &json!({"canvas": C, "id": CARD, "name": "prompt", "value": Value::Text("Two lanterns".into())})).unwrap();
    settle(&mut h);
    assert!(says(&h, "Last run cost 0.0812 USD"), "a new prompt changes nothing about the last run");
    spent(h.state_mut(), &[(7, 0, PAPER, 41_200)]);
    settle(&mut h);
    assert!(!says(&h, "Last run cost"));

    // A bypassed card isn't run.
    h.state_mut().session.dispatch("node.bypass_set", &json!({"canvas": C, "nodes": [CARD], "bypassed": true})).unwrap();
    settle(&mut h);
    assert!(!says(&h, "List price"));
}

#[test]
fn the_list_price_is_that_of_the_cards_own_key() {
    let mut app = app();
    add(&mut app, CARD, PAPER);
    spent(&mut app, &[(7, 0, PAPER, 41_200)]);
    let mut h = window(app);
    assert!(says(&h, "List price 0.04 USD per image") && says(&h, "Last run cost 0.0412 USD"));
    use_key(&mut h, Some("studio"));
    assert!(says(&h, "List price 0.09 USD per image") && !says(&h, "List price 0.04"));
    assert!(!says(&h, "Last run cost"), "that run was at the other server");
    open_picker(&mut h);
    assert!(row(&h, "paper-lantern").contains("0.09 USD, listed per image"), "{}", row(&h, "paper-lantern"));
    assert!(row(&h, "gpt-image-2.6-flare").contains("30.00 USD"), "choosing it moves the card to the main key, whose price it is");
}
