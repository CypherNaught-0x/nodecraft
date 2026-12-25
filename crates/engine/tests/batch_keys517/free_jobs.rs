//! Work that costs nothing runs whether or not the caps and what others spent can be read (#1239).
use super::*;
use nodecraft_engine::spending::record::{FOLDER, SpendingRecord};

#[test]
fn free_jobs_run_when_the_caps_cant_be_read_and_paid_ones_dont() {
    for (pricing, runs) in [
        (r#"type = "free""#, true),
        (r#"type = "per_call", price = "0.00 USD""#, true),
        (r#"type = "per_call", price = "0.01 USD""#, false),
        (r#"type = "by_usage", currency = "USD""#, false),
    ] {
        let settings = tempfile::tempdir().unwrap();
        std::fs::write(settings.path().join("config.toml"), "[budgets\n").unwrap();
        // Nor can anything be written down.
        std::fs::write(settings.path().join(FOLDER), b"in the way").unwrap();
        let mut f = fixture_of(catalog(pricing));
        f.host.share_spending(Arc::new(SpendingRecord::guest(settings.path(), true).unwrap()));
        f.host.install(&mut f.session);
        let mut request = json!({"canvas": C, "mode": "selected", "nodes": [PAINTER]});
        let q = f.session.dispatch("run.quote", &request).unwrap();
        let amounts: serde_json::Map<_, _> =
            q["totals"].as_object().unwrap().iter().map(|(currency, total)| (currency.clone(), total["micros"].clone())).collect();
        request["accept"] = json!({"token": q["token"], "partial": q["complete"] != true, "unpriced_jobs": 2, "amounts": amounts});
        f.session.dispatch("run.start", &request).unwrap();
        let notices = drive(&mut f);
        if runs {
            assert_eq!((made(&f), f.keeper.billed()), (1, 2), "{pricing}: {notices:?}");
        } else {
            assert_eq!((made(&f), f.keeper.billed()), (0, 0), "{pricing}: {notices:?}");
            assert!(failure(&notices).contains("the saved spending caps can't be read"), "{pricing}: {notices:?}");
        }
    }
}
