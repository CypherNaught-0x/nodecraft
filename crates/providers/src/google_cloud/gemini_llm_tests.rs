//! Gemini chat on Vertex AI (#1151) signed in as the stored service account: the token request,
//! then the chat on the account's own project, with the token held for later requests.
use super::tests::{NOW, PROJECT, Transport, fixed_clock, granted, ok, stored};
use crate::llm::{ChatRequest, LlmClient, Message};
use crate::{JobInput, Output, Provider, ProviderJob, Submission};
use futures::executor::block_on;
use serde_json::json;

fn answer(text: &str) -> Result<crate::HttpResponse, crate::ProviderError> {
    ok(json!({"candidates": [{"content": {"role": "model", "parts": [{"text": text}]}, "finishReason": "STOP"}],
        "usageMetadata": {"promptTokenCount": 4, "candidatesTokenCount": 1}}))
}

#[test]
fn chat_signs_in_once_and_runs_in_the_accounts_project() {
    let t = Transport::new(vec![granted("ya29.chat"), answer("pong"), answer("again")]);
    let client = LlmClient::vertex(&stored(), "us-central1", t.clone(), fixed_clock(NOW)).unwrap();
    assert!(!format!("{client:?}").contains("ya29"), "Debug shows no token");
    let ask = ChatRequest {
        model: "gemini-3.8-flash".into(),
        system: None,
        messages: vec![Message::user("ping")],
        max_tokens: None,
        temperature: None,
        tools: vec![],
    };
    assert_eq!(block_on(client.chat(&ask)).unwrap().text, "pong");
    let job = ProviderJob {
        model: "gemini-3.8-flash".into(),
        params: Default::default(),
        inputs: vec![JobInput::Text { role: "prompt".into(), text: "ping".into() }],
        idempotency_key: "k".into(),
    };
    let Submission::Finished(done) = block_on(client.submit(&job)).unwrap() else { panic!("chat finishes at submit") };
    assert_eq!(done.outputs, vec![Output::Text("again".into())]);
    assert_eq!(client.id(), "google-gemini-llm");
    let requests = t.requests();
    assert_eq!(requests.len(), 3, "one token request serves both chats");
    let (redirects, token) = &requests[0];
    assert_eq!((token.url.as_str(), *redirects), (super::TOKEN_URI, false));
    for (_, chat) in &requests[1..] {
        assert_eq!(
            chat.url,
            format!(
                "https://us-central1-aiplatform.googleapis.com/v1beta1/projects/{PROJECT}/locations/us-central1/publishers/google/models/gemini-3.8-flash:generateContent"
            )
        );
        assert!(chat.headers.contains(&("Authorization".into(), "Bearer ya29.chat".into())));
        assert!(chat.secret_headers.contains(&"authorization".into()));
    }
}

#[test]
fn a_bad_location_or_a_refused_sign_in_sends_no_chat() {
    let t = Transport::new(vec![]);
    assert!(LlmClient::vertex(&stored(), "us", t.clone(), fixed_clock(NOW)).is_err());
    let refused = Ok(crate::HttpResponse { status: 400, headers: vec![], body: br#"{"error":"invalid_grant"}"#.to_vec() });
    let t = Transport::new(vec![refused]);
    let client = LlmClient::vertex(&stored(), "global", t.clone(), fixed_clock(NOW)).unwrap();
    let ask = ChatRequest {
        model: "gemini-3.8-flash".into(),
        system: None,
        messages: vec![Message::user("ping")],
        max_tokens: None,
        temperature: None,
        tools: vec![],
    };
    assert_eq!(block_on(client.chat(&ask)).unwrap_err().kind, crate::ErrorKind::Auth);
    assert_eq!(t.requests().len(), 1, "only the token request went out");
}
