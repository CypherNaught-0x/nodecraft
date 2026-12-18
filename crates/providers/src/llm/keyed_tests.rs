//! Together, Moonshot, Z.AI, MiniMax, Perplexity, Hyperbolic and Mira (#1152): each in rig's
//! dialect for it, against canned replies.

use super::tests::Canned;
use super::*;
use crate::http::{ChunkSink, HttpResponse};
use futures::executor::block_on;
use serde_json::json;
use std::sync::Mutex;

/// A provider: its endpoint, the URL chat requests go to, and a model of its catalog.
type Vendor = (fn(ApiKey) -> Endpoint, &'static str, &'static str);

/// The providers whose models call tools.
fn with_tools() -> [Vendor; 4] {
    [
        (Endpoint::together, "https://api.together.xyz/v1/chat/completions", "zai-org/GLM-5.3"),
        (Endpoint::moonshot, "https://api.moonshot.ai/v1/chat/completions", "kimi-k3.1-pro"),
        (Endpoint::zai, "https://api.z.ai/api/paas/v4/chat/completions", "glm-5.3"),
        (Endpoint::minimax, "https://api.minimax.io/v1/chat/completions", "MiniMax-M4"),
    ]
}

/// The providers spoken to as text-only.
fn text_only() -> [Vendor; 3] {
    [
        (Endpoint::perplexity, "https://api.perplexity.ai/chat/completions", "sonar"),
        (Endpoint::hyperbolic, "https://api.hyperbolic.ai/inference/v1/chat/completions", "glm-5.3"),
        (Endpoint::mira, "https://console.mira.network/inference/v1/chat/completions", "openai/gpt-4o-mini"),
    ]
}

fn all() -> Vec<Vendor> {
    with_tools().into_iter().chain(text_only()).collect()
}

const REPLY: &str =
    r#"{"choices":[{"message":{"role":"assistant","content":"pong"},"finish_reason":"stop"}],"usage":{"prompt_tokens":9,"completion_tokens":1}}"#;

fn ask(model: &str) -> ChatRequest {
    ChatRequest {
        model: model.into(),
        system: Some("be brief".into()),
        messages: vec![Message::user("ping")],
        max_tokens: Some(64),
        temperature: None,
        tools: vec![],
    }
}

fn weather() -> Tool {
    Tool {
        name: "get_weather".into(),
        description: "Current weather for a city".into(),
        input_schema: json!({"type": "object", "properties": {"city": {"type": "string"}}, "required": ["city"]}),
        strict: false,
    }
}

/// Streams `body` back in small pieces.
struct Sse {
    body: Vec<u8>,
    seen: Mutex<Vec<HttpRequest>>,
}

impl Sse {
    fn new(events: &[&str]) -> Arc<Self> {
        let body: String = events.iter().map(|e| format!("data: {e}\n\n")).collect();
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
fn requests_go_to_each_provider_with_its_key() {
    for (endpoint, url, model) in all() {
        let http = Canned::new(200, REPLY);
        let client = LlmClient::new(endpoint(ApiKey::new("sk-vendor")), http.clone());
        let reply = block_on(client.chat(&ask(model))).unwrap();
        assert_eq!((reply.text.as_str(), reply.usage.input_tokens, reply.usage.output_tokens), ("pong", Some(9), Some(1)), "{url}");
        let req = http.request();
        assert_eq!(req.url, url);
        assert!(req.headers.contains(&("Authorization".into(), "Bearer sk-vendor".into())), "{url}");
        assert!(req.secret_headers.contains(&"authorization".to_owned()));
        let names: Vec<String> = req.headers.iter().map(|(n, _)| n.to_ascii_lowercase()).collect();
        assert!(!names.iter().any(|n| n == "user-agent" || n == "originator" || n.contains("session")), "{url}: {names:?}");
        let body = http.body();
        assert_eq!(body["model"], model);
        assert_eq!(body["messages"][0], json!({"role": "system", "content": "be brief"}), "{url}");
        assert_eq!(body["messages"][1], json!({"role": "user", "content": "ping"}), "{url}");
        assert_eq!(body["max_tokens"], 64, "{url}");
        assert!(body.get("max_completion_tokens").is_none() && body.get("tools").is_none(), "{url}: {body}");
        assert!(!client.retry_ambiguous_submit(), "{url}: a chat request that may have been sent is never resent");
        assert!(!format!("{client:?}").contains("sk-vendor"));
        assert_eq!(client.id(), endpoint(ApiKey::new("k")).id);
    }
}

#[test]
fn tool_calls_go_and_come_back() {
    for (endpoint, url, model) in with_tools() {
        let reply = r#"{"choices":[{"message":{"content":null,"tool_calls":[{"id":"call_1","type":"function","function":{"name":"get_weather","arguments":"{\"city\":\"Oslo\"}"}}]},"finish_reason":"tool_calls"}]}"#;
        let http = Canned::new(200, reply);
        let client = LlmClient::new(endpoint(ApiKey::new("k")), http.clone());
        let r = block_on(client.chat(&ChatRequest { tools: vec![weather()], ..ask(model) })).unwrap();
        assert_eq!(r.stop, StopReason::ToolUse, "{url}");
        let calls: Vec<_> = r.tool_calls().collect();
        assert_eq!((calls[0].id, calls[0].name, calls[0].input), ("call_1", "get_weather", &json!({"city": "Oslo"})), "{url}");
        let body = http.body();
        assert_eq!(
            body["tools"][0],
            json!({"type": "function", "function": {"name": "get_weather", "description": "Current weather for a city", "parameters": weather().input_schema}}),
            "{url}: tools go as written"
        );
        assert!(body.get("tool_choice").is_none(), "{url}");
        // The next turn sends the call and its result back.
        let mut next = ChatRequest { tools: vec![weather()], ..ask(model) };
        next.messages.push(r.message.clone());
        next.messages.push(Message { role: Role::User, parts: vec![Part::ToolResult { id: "call_1".into(), content: "4 °C".into(), is_error: false }] });
        let http = Canned::new(200, REPLY);
        block_on(LlmClient::new(endpoint(ApiKey::new("k")), http.clone()).chat(&next)).unwrap();
        let body = http.body();
        assert_eq!(body["messages"][2]["tool_calls"][0]["function"], json!({"name": "get_weather", "arguments": "{\"city\":\"Oslo\"}"}), "{url}");
        assert_eq!(body["messages"][3], json!({"role": "tool", "tool_call_id": "call_1", "content": "4 °C"}), "{url}");
    }
}

#[test]
fn streamed_replies_with_tool_calls_and_the_stream_guard() {
    let events = [
        r#"{"choices":[{"delta":{"role":"assistant","content":"Checking"}}]}"#,
        r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_a","type":"function","function":{"name":"get_weather","arguments":"{\"ci"}}]}}]}"#,
        r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"ty\":\"Oslo\"}"}}]}}]}"#,
        r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":20,"completion_tokens":9}}"#,
        "[DONE]",
    ];
    for (endpoint, url, model) in with_tools() {
        let http = Sse::new(&events);
        let client = LlmClient::new(endpoint(ApiKey::new("k")), http.clone());
        let mut pieces = Vec::new();
        let r = block_on(client.chat_stream(&ChatRequest { tools: vec![weather()], ..ask(model) }, &mut |t| pieces.push(t.to_owned()))).unwrap();
        assert_eq!(pieces.concat(), "Checking", "{url}");
        assert_eq!(
            r.message.parts,
            vec![Part::Text("Checking".into()), Part::ToolUse { id: "call_a".into(), name: "get_weather".into(), input: json!({"city": "Oslo"}) }],
            "{url}"
        );
        assert_eq!((r.stop, r.usage.input_tokens, r.usage.output_tokens), (StopReason::ToolUse, Some(20), Some(9)), "{url}");
        let sent: Value = serde_json::from_slice(&http.seen.lock().unwrap()[0].body).unwrap();
        assert_eq!(sent["stream"], true, "{url}");
    }
    // The stream guard holds for every dialect, the text-only ones too.
    let huge = r#"{"choices":[{"delta":{"tool_calls":[{"index":100000000000,"id":"a","function":{"name":"f","arguments":"{}"}}]}}]}"#;
    for (endpoint, url, model) in all() {
        let e = block_on(LlmClient::new(endpoint(ApiKey::new("k")), Sse::new(&[huge])).chat_stream(&ask(model), &mut |_| {})).unwrap_err();
        assert_eq!((e.kind, e.message.as_str()), (ErrorKind::Malformed, "the reply has too many tool calls"), "{url}");
    }
}

#[test]
fn text_only_providers_stream_text() {
    let events = [
        r#"{"choices":[{"delta":{"role":"assistant","content":"po"}}]}"#,
        r#"{"choices":[{"delta":{"content":"ng"},"finish_reason":"stop"}],"usage":{"prompt_tokens":9,"completion_tokens":2}}"#,
        "[DONE]",
    ];
    for (endpoint, url, model) in text_only() {
        let http = Sse::new(&events);
        let mut pieces = Vec::new();
        let r = block_on(LlmClient::new(endpoint(ApiKey::new("k")), http.clone()).chat_stream(&ask(model), &mut |t| pieces.push(t.to_owned()))).unwrap();
        assert_eq!((pieces.concat().as_str(), r.text.as_str(), r.stop), ("pong", "pong", StopReason::EndTurn), "{url}");
        assert_eq!((r.usage.input_tokens, r.usage.output_tokens), (Some(9), Some(2)), "{url}");
        let sent: Value = serde_json::from_slice(&http.seen.lock().unwrap()[0].body).unwrap();
        assert_eq!((sent["stream"].clone(), sent.get("tools")), (json!(true), None), "{url}");
    }
}

/// The dialects rig has for Perplexity, Hyperbolic and Mira take no tools (they would be dropped
/// with a warning) and Mira's flattens content to strings: such a request is refused before it is
/// sent, with what to do instead.
#[test]
fn text_only_providers_refuse_tools_and_media_before_sending() {
    let png = Part::Image { mime: "image/png".into(), bytes: Arc::from(&b"PNG"[..]) };
    let pdf = Part::Document { mime: "application/pdf".into(), bytes: Arc::from(&b"%PDF"[..]) };
    for (endpoint, url, model) in text_only() {
        let http = Canned::new(200, REPLY);
        let client = LlmClient::new(endpoint(ApiKey::new("k")), http.clone());
        let e = block_on(client.chat(&ChatRequest { tools: vec![weather()], ..ask(model) })).unwrap_err();
        assert_eq!(e.kind, ErrorKind::UnsupportedInput, "{url}");
        assert!(e.message.contains("text-only and can't call tools") && e.message.contains("remove the tools"), "{url}: {}", e.message);
        // A conversation that already holds tool turns can't go either.
        let mut turns = ask(model);
        turns.messages.push(Message { role: Role::Assistant, parts: vec![Part::ToolUse { id: "c".into(), name: "f".into(), input: json!({}) }] });
        turns.messages.push(Message { role: Role::User, parts: vec![Part::ToolResult { id: "c".into(), content: "x".into(), is_error: false }] });
        assert_eq!(block_on(client.chat(&turns)).unwrap_err().kind, ErrorKind::UnsupportedInput, "{url}");
        for media in [png.clone(), pdf.clone()] {
            let mut r = ask(model);
            r.messages[0].parts.push(media);
            let e = block_on(client.chat_stream(&r, &mut |_| {})).unwrap_err();
            assert_eq!(e.kind, ErrorKind::UnsupportedInput, "{url}");
            assert!(e.message.contains("text-only"), "{url}: {}", e.message);
        }
        assert!(http.seen.lock().unwrap().is_empty(), "{url}: nothing was sent");
    }
}

#[test]
fn error_replies_keep_their_kinds() {
    for (endpoint, url, model) in all() {
        let limited = Canned::with_headers(429, r#"{"error":{"message":"slow down","code":"rate_limit_exceeded"}}"#, vec![("retry-after".into(), "4".into())]);
        let e = block_on(LlmClient::new(endpoint(ApiKey::new("k")), limited).chat(&ask(model))).unwrap_err();
        assert_eq!((e.kind, e.retry_after_ms, e.message.as_str()), (ErrorKind::RateLimited, Some(4000), "slow down"), "{url}");
        let e = block_on(LlmClient::new(endpoint(ApiKey::new("k")), Canned::new(401, r#"{"error":{"message":"bad key"}}"#)).chat(&ask(model))).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Auth, "{url}");
        let e = block_on(LlmClient::new(endpoint(ApiKey::new("k")), Canned::new(402, r#"{"message":"no credit"}"#)).chat(&ask(model))).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Budget, "{url}");
        let quota = Canned::new(429, r#"{"error":{"message":"out of credit","code":"insufficient_quota"}}"#);
        assert_eq!(block_on(LlmClient::new(endpoint(ApiKey::new("k")), quota).chat(&ask(model))).unwrap_err().kind, ErrorKind::Budget, "{url}");
        let e = block_on(LlmClient::new(endpoint(ApiKey::new("k")), Canned::new(503, "busy")).chat(&ask(model))).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Busy, "{url}");
        // An error event inside a streamed 200 reply.
        let e = block_on(
            LlmClient::new(endpoint(ApiKey::new("k")), Sse::new(&[r#"{"error":{"message":"overloaded","code":"rate_limit_exceeded"}}"#]))
                .chat_stream(&ask(model), &mut |_| {}),
        )
        .unwrap_err();
        assert_eq!((e.kind, e.message.as_str()), (ErrorKind::RateLimited, "overloaded"), "{url}");
    }
}

/// Z.AI's own codes: an exhausted balance arrives as a 429 and is a budget error, not a rate
/// limit to retry; a prompt over the context and refused content keep their kinds, whole or
/// streamed. Other providers' errors with the same numbers go by OpenAI's rules.
#[test]
fn zai_error_codes_keep_their_kinds() {
    let zai = |http: Arc<dyn crate::http::Http>| LlmClient::new(Endpoint::zai(ApiKey::new("k")), http);
    let balance = Canned::new(429, r#"{"error":{"code":"1113","message":"Insufficient balance or no resource package. Please recharge."}}"#);
    let e = block_on(zai(balance).chat(&ask("glm-5.3"))).unwrap_err();
    assert_eq!((e.kind, e.message.as_str()), (ErrorKind::Budget, "Insufficient balance or no resource package. Please recharge."));
    let long = Canned::new(400, r#"{"error":{"code":1261,"message":"Prompt exceeds max length"}}"#);
    assert_eq!(block_on(zai(long).chat(&ask("glm-5.3"))).unwrap_err().kind, ErrorKind::UnsupportedInput);
    let unsafe_content = Canned::new(400, r#"{"error":{"code":"1301","message":"The content may contain unsafe or sensitive content."}}"#);
    assert_eq!(block_on(zai(unsafe_content).chat(&ask("glm-5.3"))).unwrap_err().kind, ErrorKind::BlockedContent);
    let streamed =
        block_on(zai(Sse::new(&[r#"{"error":{"code":"1113","message":"Insufficient balance"}}"#])).chat_stream(&ask("glm-5.3"), &mut |_| {})).unwrap_err();
    assert_eq!(streamed.kind, ErrorKind::Budget);
    // A plain rate limit is still one, and the same code from another provider means nothing.
    let limited = Canned::new(429, r#"{"error":{"code":"1302","message":"High concurrency"}}"#);
    assert_eq!(block_on(zai(limited).chat(&ask("glm-5.3"))).unwrap_err().kind, ErrorKind::RateLimited);
    let other = Canned::new(429, r#"{"error":{"code":"1113","message":"slow down"}}"#);
    let e = block_on(LlmClient::new(Endpoint::together(ApiKey::new("k")), other).chat(&ask("zai-org/GLM-5.3"))).unwrap_err();
    assert_eq!(e.kind, ErrorKind::RateLimited);
}

/// Kimi, GLM and MiniMax return their reasoning beside the answer and want it back in later
/// turns: it is kept, never shown as answer text, and sent back to them only.
#[test]
fn moonshot_zai_and_minimax_reasoning_goes_back() {
    let reply = r#"{"choices":[{"message":{"content":null,"reasoning_content":"Look it up.","tool_calls":[{"id":"call_1","type":"function","function":{"name":"get_weather","arguments":"{\"city\":\"Oslo\"}"}}]},"finish_reason":"tool_calls"}]}"#;
    let keeping: [Vendor; 3] = [with_tools()[1], with_tools()[2], with_tools()[3]];
    for (endpoint, url, model) in keeping {
        let r =
            block_on(LlmClient::new(endpoint(ApiKey::new("k")), Canned::new(200, reply)).chat(&ChatRequest { tools: vec![weather()], ..ask(model) })).unwrap();
        assert_eq!(r.message.parts[0], Part::Opaque { dialect: Dialect::OpenAi, block: json!({"reasoning_content": "Look it up."}) }, "{url}");
        assert_eq!(r.text, "", "{url}: reasoning isn't the answer");
        let mut next = ChatRequest { tools: vec![weather()], ..ask(model) };
        next.messages.push(r.message.clone());
        next.messages.push(Message { role: Role::User, parts: vec![Part::ToolResult { id: "call_1".into(), content: "4 °C".into(), is_error: false }] });
        let http = Canned::new(200, REPLY);
        block_on(LlmClient::new(endpoint(ApiKey::new("k")), http.clone()).chat(&next)).unwrap();
        let body = http.body();
        assert_eq!(body["messages"][2]["reasoning_content"], "Look it up.", "{url}: {body}");
        assert_eq!(body["messages"][2]["tool_calls"][0]["id"], "call_1", "{url}");
        // Streamed reasoning is kept too, and isn't streamed as answer text.
        let events = [
            r#"{"choices":[{"delta":{"role":"assistant","reasoning_content":"Think"}}]}"#,
            r#"{"choices":[{"delta":{"reasoning_content":"ing."}}]}"#,
            r#"{"choices":[{"delta":{"content":"pong"},"finish_reason":"stop"}]}"#,
            "[DONE]",
        ];
        let mut pieces = Vec::new();
        let r = block_on(LlmClient::new(endpoint(ApiKey::new("k")), Sse::new(&events)).chat_stream(&ask(model), &mut |t| pieces.push(t.to_owned()))).unwrap();
        assert_eq!(pieces.concat(), "pong", "{url}");
        assert_eq!(
            r.message.parts,
            vec![Part::Opaque { dialect: Dialect::OpenAi, block: json!({"reasoning_content": "Thinking."}) }, Part::Text("pong".into())],
            "{url}"
        );
    }
    // Together, a gateway of many models, keeps none, as before.
    let r = block_on(LlmClient::new(Endpoint::together(ApiKey::new("k")), Canned::new(200, reply)).chat(&ChatRequest { tools: vec![weather()], ..ask("m") }))
        .unwrap();
    assert!(!r.message.parts.iter().any(|p| matches!(p, Part::Opaque { .. })));
}

/// Reasoning is billed as reply tokens: the settled reply tokens are the largest of what the
/// reply counts (`completion_tokens`, or the total less the prompt), whole and streamed, and an
/// absent count stays unknown.
#[test]
fn reply_tokens_are_settled_with_reasoning() {
    let usage = r#"{"prompt_tokens":26,"completion_tokens":472,"total_tokens":498,"completion_tokens_details":{"reasoning_tokens":304}}"#;
    let whole = format!(r#"{{"choices":[{{"message":{{"content":"pong"}},"finish_reason":"stop"}}],"usage":{usage}}}"#);
    let below =
        r#"{"choices":[{"message":{"content":"pong"},"finish_reason":"stop"}],"usage":{"prompt_tokens":26,"completion_tokens":168,"total_tokens":498}}"#;
    let none = r#"{"choices":[{"message":{"content":"pong"},"finish_reason":"stop"}]}"#;
    for (endpoint, url, model) in all() {
        let r = block_on(LlmClient::new(endpoint(ApiKey::new("k")), Canned::new(200, &whole)).chat(&ask(model))).unwrap();
        assert_eq!((r.usage.input_tokens, r.usage.output_tokens), (Some(26), Some(472)), "{url}: nothing counted twice");
        let r = block_on(LlmClient::new(endpoint(ApiKey::new("k")), Canned::new(200, below)).chat(&ask(model))).unwrap();
        assert_eq!(r.usage.output_tokens, Some(472), "{url}: a total beyond the completion is billed reasoning");
        let r = block_on(LlmClient::new(endpoint(ApiKey::new("k")), Canned::new(200, none)).chat(&ask(model))).unwrap();
        assert_eq!((r.usage.input_tokens, r.usage.output_tokens), (None, None), "{url}");
        let events = [r#"{"choices":[{"delta":{"content":"pong"},"finish_reason":"stop"}]}"#, &format!(r#"{{"choices":[],"usage":{usage}}}"#), "[DONE]"];
        let r = block_on(LlmClient::new(endpoint(ApiKey::new("k")), Sse::new(&events)).chat_stream(&ask(model), &mut |_| {})).unwrap();
        assert_eq!(r.usage.output_tokens, Some(472), "{url}: streamed too");
    }
}

/// Z.AI's own finish reasons, as rig's Z.AI dialect reads them: a filtered reply is blocked
/// content, and a context window run out is a cut-off reply.
#[test]
fn zai_finish_reasons() {
    let finish = |reason: &str| format!(r#"{{"choices":[{{"message":{{"content":"par"}},"finish_reason":"{reason}"}}]}}"#);
    let e = block_on(LlmClient::new(Endpoint::zai(ApiKey::new("k")), Canned::new(200, &finish("sensitive"))).chat(&ask("glm-5.3"))).unwrap_err();
    assert_eq!(e.kind, ErrorKind::BlockedContent);
    let r =
        block_on(LlmClient::new(Endpoint::zai(ApiKey::new("k")), Canned::new(200, &finish("model_context_window_exceeded"))).chat(&ask("glm-5.3"))).unwrap();
    assert_eq!(r.stop, StopReason::MaxTokens);
}
