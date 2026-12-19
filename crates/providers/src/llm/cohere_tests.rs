//! Cohere's native chat API (#1152), on rig's Cohere chat wire, against canned replies shaped as
//! https://docs.cohere.com/reference/chat documents them.

use super::tests::Canned;
use super::*;
use crate::http::{ChunkSink, HttpResponse};
use futures::executor::block_on;
use serde_json::json;
use std::sync::Mutex;

const MODEL: &str = "command-r-08-2024";
const URL: &str = "https://api.cohere.com/v2/chat";

/// Billed 5 in, 1 out; the model read 70 tokens (Cohere's own prompt template included).
const USAGE: &str = r#"{"billed_units":{"input_tokens":5,"output_tokens":1},"tokens":{"input_tokens":70,"output_tokens":3}}"#;

fn reply_with(message: &str, finish: &str) -> String {
    format!(r#"{{"id":"r1","finish_reason":"{finish}","message":{message},"usage":{USAGE}}}"#)
}

fn pong() -> String {
    reply_with(r#"{"role":"assistant","content":[{"type":"text","text":"pong"}]}"#, "COMPLETE")
}

fn ask() -> ChatRequest {
    ChatRequest {
        model: MODEL.into(),
        system: Some("be brief".into()),
        messages: vec![Message::user("ping")],
        max_tokens: Some(64),
        temperature: Some(0.3),
        tools: vec![],
    }
}

fn weather(strict: bool) -> Tool {
    Tool {
        name: "get_weather".into(),
        description: "Current weather for a city".into(),
        input_schema: json!({"type": "object", "properties": {"city": {"type": "string"}}, "required": ["city"]}),
        strict,
    }
}

fn client(http: Arc<dyn Http>) -> LlmClient {
    LlmClient::new(Endpoint::cohere(ApiKey::new("co-key")), http)
}

/// Streams `events` back in small pieces, each as Cohere names it.
struct Sse {
    body: Vec<u8>,
    seen: Mutex<Vec<HttpRequest>>,
}

impl Sse {
    fn new(events: &[&str]) -> Arc<Self> {
        let body: String = events
            .iter()
            .map(|e| {
                let kind = serde_json::from_str::<Value>(e).ok().and_then(|v| v.get("type").and_then(Value::as_str).map(str::to_owned)).unwrap_or_default();
                format!("event: {kind}\ndata: {e}\n\n")
            })
            .collect();
        Arc::new(Self { body: body.into_bytes(), seen: Mutex::default() })
    }
}

impl Http for Sse {
    fn send(&self, _request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        Box::pin(async { Err(ProviderError::new(ErrorKind::Server, "only streamed requests are expected")) })
    }
    fn send_streaming<'a>(&'a self, request: HttpRequest, on_chunk: &'a mut ChunkSink<'a>) -> BoxFuture<'a, Result<HttpResponse, ProviderError>> {
        self.seen.lock().unwrap().push(request);
        Box::pin(async move {
            for piece in self.body.chunks(13) {
                on_chunk(piece)?;
            }
            Ok(HttpResponse { status: 200, headers: vec![], body: Vec::new() })
        })
    }
}

#[test]
fn requests_go_to_the_native_api_with_the_key() {
    let http = Canned::new(200, &pong());
    let client = client(http.clone());
    let reply = block_on(client.chat(&ask())).unwrap();
    assert_eq!((reply.text.as_str(), reply.stop), ("pong", StopReason::EndTurn));
    let req = http.request();
    assert_eq!(req.url, URL);
    assert!(req.headers.contains(&("Authorization".into(), "Bearer co-key".into())));
    assert!(req.secret_headers.contains(&"authorization".to_owned()));
    let names: Vec<String> = req.headers.iter().map(|(n, _)| n.to_ascii_lowercase()).collect();
    assert!(!names.iter().any(|n| n == "user-agent" || n == "originator" || n.contains("session") || n.starts_with("x-client")), "{names:?}");
    let body = http.body();
    assert_eq!(body["model"], MODEL);
    assert_eq!(body["messages"], json!([{"role": "system", "content": "be brief"}, {"role": "user", "content": "ping"}]));
    assert_eq!((body["max_tokens"].clone(), body["temperature"].clone()), (json!(64), json!(0.3)));
    assert!(body.get("stream").is_none() && body.get("tools").is_none() && body.get("strict_tools").is_none(), "{body}");
    assert!(!client.retry_ambiguous_submit(), "a chat request that may have been sent is never resent");
    assert!(!format!("{client:?}").contains("co-key"));
    assert_eq!(client.id(), "cohere");
}

/// Replies settle on `billed_units`, what Cohere charges for; the `tokens` the model read and
/// wrote include Cohere's own template and are only the fallback.
#[test]
fn replies_settle_on_billed_units() {
    let r = block_on(client(Canned::new(200, &pong())).chat(&ask())).unwrap();
    assert_eq!((r.usage.input_tokens, r.usage.output_tokens), (Some(5), Some(1)));
    let unbilled = r#"{"id":"r","finish_reason":"COMPLETE","message":{"content":[{"type":"text","text":"pong"}]},"usage":{"tokens":{"input_tokens":70,"output_tokens":3}}}"#;
    let r = block_on(client(Canned::new(200, unbilled)).chat(&ask())).unwrap();
    assert_eq!((r.usage.input_tokens, r.usage.output_tokens), (Some(70), Some(3)));
    let uncounted = r#"{"id":"r","finish_reason":"COMPLETE","message":{"content":[{"type":"text","text":"pong"}]}}"#;
    let r = block_on(client(Canned::new(200, uncounted)).chat(&ask())).unwrap();
    assert_eq!((r.usage.input_tokens, r.usage.output_tokens), (None, None));
}

#[test]
fn streamed_text_settles_too() {
    let end = format!(r#"{{"type":"message-end","delta":{{"finish_reason":"COMPLETE","usage":{USAGE}}}}}"#);
    let events = [
        r#"{"id":"r","type":"message-start","delta":{"message":{"role":"assistant","content":[],"tool_plan":"","tool_calls":[],"citations":[]}}}"#,
        r#"{"type":"content-start","index":0,"delta":{"message":{"content":{"type":"text","text":""}}}}"#,
        r#"{"type":"content-delta","index":0,"delta":{"message":{"content":{"text":"po"}}}}"#,
        r#"{"type":"content-delta","index":0,"delta":{"message":{"content":{"text":"ng"}}}}"#,
        r#"{"type":"content-end","index":0}"#,
        &end,
    ];
    let http = Sse::new(&events);
    let mut pieces = Vec::new();
    let r = block_on(client(http.clone()).chat_stream(&ask(), &mut |t| pieces.push(t.to_owned()))).unwrap();
    assert_eq!((pieces.concat().as_str(), r.text.as_str(), r.stop.clone()), ("pong", "pong", StopReason::EndTurn));
    assert_eq!((r.usage.input_tokens, r.usage.output_tokens), (Some(5), Some(1)));
    let sent = http.seen.lock().unwrap()[0].clone();
    assert_eq!(sent.url, URL);
    assert_eq!(serde_json::from_slice::<Value>(&sent.body).unwrap()["stream"], true);
}

#[test]
fn tool_calls_go_and_come_back() {
    let call = r#"{"role":"assistant","tool_plan":"I will look it up.","tool_calls":[{"id":"get_weather_1","type":"function","function":{"name":"get_weather","arguments":"{\"city\":\"Oslo\"}"}}]}"#;
    let http = Canned::new(200, &reply_with(call, "TOOL_CALL"));
    let r = block_on(client(http.clone()).chat(&ChatRequest { tools: vec![weather(false)], ..ask() })).unwrap();
    assert_eq!(r.stop, StopReason::ToolUse);
    assert_eq!(r.message.parts, vec![Part::ToolUse { id: "get_weather_1".into(), name: "get_weather".into(), input: json!({"city": "Oslo"}) }]);
    assert_eq!(r.text, "", "the tool plan isn't the answer");
    let body = http.body();
    assert_eq!(
        body["tools"],
        json!([{"type": "function", "function": {"name": "get_weather", "description": "Current weather for a city", "parameters": weather(false).input_schema}}])
    );
    assert!(body.get("tool_choice").is_none() && body.get("strict_tools").is_none(), "{body}");
    // The next turn sends the call and its result back, as Cohere documents them.
    let mut next = ChatRequest { tools: vec![weather(false)], ..ask() };
    next.messages.push(r.message.clone());
    next.messages.push(Message { role: Role::User, parts: vec![Part::ToolResult { id: "get_weather_1".into(), content: "4 °C".into(), is_error: false }] });
    let http = Canned::new(200, &pong());
    block_on(client(http.clone()).chat(&next)).unwrap();
    let body = http.body();
    assert_eq!(body["messages"][2]["role"], "assistant");
    assert_eq!(body["messages"][2]["tool_calls"][0]["id"], "get_weather_1");
    assert_eq!(body["messages"][2]["tool_calls"][0]["function"], json!({"name": "get_weather", "arguments": "{\"city\":\"Oslo\"}"}));
    assert_eq!(body["messages"][3], json!({"role": "tool", "tool_call_id": "get_weather_1", "content": "4 °C"}));
    // Arguments that weren't a JSON object go back as they came.
    let mut odd = ChatRequest { tools: vec![weather(false)], ..ask() };
    odd.messages.push(Message { role: Role::Assistant, parts: vec![Part::ToolUse { id: "c".into(), name: "get_weather".into(), input: json!("{city") }] });
    odd.messages.push(Message { role: Role::User, parts: vec![Part::ToolResult { id: "c".into(), content: "?".into(), is_error: true }] });
    let http = Canned::new(200, &pong());
    block_on(client(http.clone()).chat(&odd)).unwrap();
    assert_eq!(http.body()["messages"][2]["tool_calls"][0]["function"]["arguments"], "{city", "{}", http.body());
}

/// Cohere holds every tool to its schema with one `strict_tools` flag, not a flag per tool: it is
/// asked for only when every tool asks for it.
#[test]
fn strict_tools_are_cohere_s_own_flag() {
    let both = ChatRequest { tools: vec![weather(true), Tool { name: "other".into(), ..weather(true) }], ..ask() };
    let http = Canned::new(200, &pong());
    block_on(client(http.clone()).chat(&both)).unwrap();
    let body = http.body();
    assert_eq!(body["strict_tools"], true);
    assert!(body["tools"].as_array().unwrap().iter().all(|t| t["function"].get("strict").is_none()), "{body}");
    let mixed = ChatRequest { tools: vec![weather(true), Tool { name: "other".into(), ..weather(false) }], ..ask() };
    let http = Canned::new(200, &pong());
    block_on(client(http.clone()).chat(&mixed)).unwrap();
    assert!(http.body().get("strict_tools").is_none());
}

#[test]
fn streamed_tool_calls_and_the_stream_guard() {
    let events = [
        r#"{"id":"r","type":"message-start","delta":{"message":{"role":"assistant","content":[],"tool_plan":"","tool_calls":[],"citations":[]}}}"#,
        r#"{"type":"tool-plan-delta","delta":{"message":{"tool_plan":"I will look it up."}}}"#,
        r#"{"type":"tool-call-start","index":0,"delta":{"message":{"tool_calls":{"id":"get_weather_1","type":"function","function":{"name":"get_weather","arguments":""}}}}}"#,
        r#"{"type":"tool-call-delta","index":0,"delta":{"message":{"tool_calls":{"function":{"arguments":"{\"city\":"}}}}}"#,
        r#"{"type":"tool-call-delta","index":0,"delta":{"message":{"tool_calls":{"function":{"arguments":"\"Oslo\"}"}}}}}"#,
        r#"{"type":"tool-call-end","index":0}"#,
        r#"{"type":"message-end","delta":{"finish_reason":"TOOL_CALL","usage":{"billed_units":{"input_tokens":20,"output_tokens":9}}}}"#,
    ];
    let mut pieces = Vec::new();
    let r = block_on(client(Sse::new(&events)).chat_stream(&ChatRequest { tools: vec![weather(false)], ..ask() }, &mut |t| pieces.push(t.to_owned()))).unwrap();
    assert_eq!(pieces.concat(), "", "the plan isn't streamed as the answer");
    assert_eq!(r.message.parts, vec![Part::ToolUse { id: "get_weather_1".into(), name: "get_weather".into(), input: json!({"city": "Oslo"}) }]);
    assert_eq!((r.stop, r.usage.input_tokens, r.usage.output_tokens), (StopReason::ToolUse, Some(20), Some(9)));
    // An index past the reply's limit is refused before the wire reads it.
    let huge = r#"{"type":"tool-call-start","index":100000000000,"delta":{"message":{"tool_calls":{"id":"a","type":"function","function":{"name":"f","arguments":""}}}}}"#;
    let e = block_on(client(Sse::new(&[huge])).chat_stream(&ask(), &mut |_| {})).unwrap_err();
    assert_eq!((e.kind, e.message.as_str()), (ErrorKind::Malformed, "the reply has too many parts"));
    let unnamed = reply_with(r#"{"role":"assistant","tool_calls":[{"id":"c","type":"function","function":{"arguments":"{}"}}]}"#, "TOOL_CALL");
    let e = block_on(client(Canned::new(200, &unnamed)).chat(&ask())).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Malformed);
}

#[test]
fn error_replies_keep_their_kinds() {
    let limited = Canned::with_headers(429, r#"{"id":"e1","message":"too many requests"}"#, vec![("retry-after".into(), "4".into())]);
    let e = block_on(client(limited).chat(&ask())).unwrap_err();
    assert_eq!((e.kind, e.retry_after_ms, e.message.as_str()), (ErrorKind::RateLimited, Some(4000), "too many requests"));
    for (status, kind) in
        [(401, ErrorKind::Auth), (498, ErrorKind::Auth), (402, ErrorKind::Budget), (404, ErrorKind::NotFound), (503, ErrorKind::Busy), (500, ErrorKind::Server)]
    {
        let e = block_on(client(Canned::new(status, r#"{"id":"e","message":"no"}"#)).chat(&ask())).unwrap_err();
        assert_eq!(e.kind, kind, "{status}");
    }
    let e = block_on(client(Canned::new(400, r#"{"id":"e","message":"too many tokens: size limit exceeded by 1200 tokens"}"#)).chat(&ask())).unwrap_err();
    assert!(e.is_context_limit(), "{e:?}");
    assert_eq!(block_on(client(Canned::new(502, "<html>bad gateway</html>")).chat(&ask())).unwrap_err().kind, ErrorKind::Server);
    // Cohere's error body sent with a success status, whole or as a stream's only event.
    let e = block_on(client(Canned::new(200, r#"{"id":"e","message":"internal error"}"#)).chat(&ask())).unwrap_err();
    assert_eq!((e.kind, e.message.as_str()), (ErrorKind::Server, "internal error"));
    let e = block_on(client(Sse::new(&[r#"{"id":"e","message":"internal error"}"#])).chat_stream(&ask(), &mut |_| {})).unwrap_err();
    assert_eq!((e.kind, e.message.as_str()), (ErrorKind::Server, "internal error"));
    // A reply Cohere ended with an error is one.
    let failed = reply_with(r#"{"role":"assistant","content":[{"type":"text","text":"par"}]}"#, "ERROR");
    assert_eq!(block_on(client(Canned::new(200, &failed)).chat(&ask())).unwrap_err().kind, ErrorKind::Server);
    let cut = reply_with(r#"{"role":"assistant","content":[{"type":"text","text":"par"}]}"#, "MAX_TOKENS");
    assert_eq!(block_on(client(Canned::new(200, &cut)).chat(&ask())).unwrap().stop, StopReason::MaxTokens);
}

/// Images and PDFs aren't checked against Cohere's chat here: they are refused before sending.
#[test]
fn media_is_refused_before_sending() {
    let http = Canned::new(200, &pong());
    for media in [
        Part::Image { mime: "image/png".into(), bytes: Arc::from(&b"PNG"[..]) },
        Part::Document { mime: "application/pdf".into(), bytes: Arc::from(&b"%PDF"[..]) },
    ] {
        let mut r = ask();
        r.messages[0].parts.push(media);
        let e = block_on(client(http.clone()).chat(&r)).unwrap_err();
        assert_eq!(e.kind, ErrorKind::UnsupportedInput);
        assert!(e.message.contains("Cohere") && e.message.contains("text only"), "{}", e.message);
    }
    assert!(http.seen.lock().unwrap().is_empty());
}
