//! A response body is hostile input, and the JSON parser's own depth limit has to hold for all of
//! it. RUSTSEC-2026-0650: with the `raw_value` feature, which this crate turns on for the whole
//! app, serde_json before 1.0.157 parsed the text of a specially named key with a fresh limit each
//! time, so a small body could overflow the stack, which aborts the app and can't be caught.

/// 120 nested arrays inside the special key, `layers` times over, each one escaped into the next.
fn nested_raw_values(layers: usize) -> String {
    let mut body = "1".to_owned();
    for _ in 0..layers {
        let text = format!("{}{body}{}", "[".repeat(120), "]".repeat(120)).replace('\\', "\\u005c").replace('"', "\\u0022");
        body = format!(r#"{{"$serde_json::private::RawValue":"{text}"}}"#);
    }
    body
}

#[test]
fn nested_raw_values_are_refused_without_overflowing_the_stack() {
    let body = nested_raw_values(400);
    let refused = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || serde_json::from_str::<serde_json::Value>(&body).map(std::mem::forget).is_err())
        .unwrap()
        .join()
        .unwrap();
    assert!(refused);
}
