//! `serve` is held to the caps saved in the app, together with every other program (#1239).
use super::*;
use nodecraft_engine::spending::record::SpendingRecord;
use nodecraft_types::Currency;

struct Paint {
    served: Served,
    port: String,
}

impl Paint {
    fn run(&self) -> Value {
        let (status, queued) = self.served.submit(&json!({"inputs": {&*self.port: "a fox"}}), None);
        assert_eq!(status, 202, "{queued}");
        self.served.finished(queued["id"].as_str().unwrap())
    }
}

/// A server of [`painting`] that keeps to what `settings` says.
fn paint(settings: &std::path::Path, mock: &MockProvider, max_total: Option<(String, u64)>) -> Paint {
    let mock = mock.clone();
    let load = move || {
        let maker = move || -> Result<Box<crate::quote::Maker<'static>>, nodecraft_types::Error> {
            let mock = mock.clone();
            Ok(Box::new(move |_: &str| Ok(std::sync::Arc::new(mock.clone()) as std::sync::Arc<dyn nodecraft_providers::Provider>)))
        };
        Ok(Loaded { snapshot: painting(None), origin: None, maker: Box::new(maker) })
    };
    let dir = tempfile::tempdir().unwrap();
    let file = nodecraft_automation::control::private_dir(dir.path()).unwrap().join("serve.json");
    let mut policy = Policy::default();
    policy.max_cost.insert("USD".into(), 1_000_000);
    let spend = crate::run::Spend::in_folder(settings, false).unwrap();
    let config = Config { listen: SocketAddr::from(([127, 0, 0, 1], 0)), token_file: Some(file), policy, webhooks: None, max_total, spend };
    let server = start(config, load).unwrap();
    let served = Served { addr: server.addr, token: server.token.to_hex(), _dir: dir };
    let (_, listed) = served.json("GET", "/techniques", &[], "");
    let port = listed["techniques"][0]["inputs"][0]["port"].as_str().unwrap().to_owned();
    Paint { served, port }
}

fn mock() -> MockProvider {
    MockProvider::new("fal", [("fal-ai/ideogram/v3".to_owned(), MockModel::new(MockOutput::Image))])
}

fn save(settings: &std::path::Path, caps: &str) {
    std::fs::write(settings.join("config.toml"), format!("schema_version = 2\n[budgets]\n{caps}\n")).unwrap();
}

#[test]
fn two_servers_share_one_saved_cap_and_follow_a_change_of_it() {
    let settings = tempfile::tempdir().unwrap();
    save(settings.path(), "total_usd_cents = 12");
    let mock = mock();
    let (a, b) = (paint(settings.path(), &mock, None), paint(settings.path(), &mock, None));
    for (server, status) in [(&a, "succeeded"), (&b, "succeeded"), (&a, "failed"), (&b, "failed")] {
        let run = server.run();
        assert_eq!(run["status"], status, "{run}");
    }
    assert_eq!(mock.requests().len(), 2);
    // Raised in the app, it holds from the next run on, without a restart.
    save(settings.path(), "total_usd_cents = 18");
    assert_eq!(a.run()["status"], "succeeded");
    assert_eq!(b.run()["status"], "failed");
    let spent = SpendingRecord::look(settings.path()).unwrap();
    assert_eq!(spent.total[&Currency::USD].micros, 180_000);
    // Damaged later, nothing paid runs, and the answer says why.
    save(settings.path(), "total_usd_cents = 500");
    assert_eq!(a.run()["status"], "succeeded");
    std::fs::write(settings.path().join("config.toml"), "[budgets").unwrap();
    let refused = a.run();
    assert_eq!(refused["status"], "failed");
    assert!(refused["error"]["message"].as_str().unwrap().contains("config.toml"), "{refused}");
    assert_eq!(mock.requests().len(), 4);
}

#[test]
fn a_servers_own_total_holds_over_its_runs_beside_the_saved_caps() {
    let settings = tempfile::tempdir().unwrap();
    let mock = mock();
    let server = paint(settings.path(), &mock, Some(("USD".into(), 60_000)));
    assert_eq!(server.run()["status"], "succeeded");
    let refused = server.run();
    assert_eq!(refused["status"], "failed");
    assert!(refused["error"]["message"].as_str().unwrap().contains("--max-total"), "{refused}");
    // It is this server's alone: the next one starts at nothing.
    assert_eq!(paint(settings.path(), &mock, Some(("USD".into(), 60_000))).run()["status"], "succeeded");
}
