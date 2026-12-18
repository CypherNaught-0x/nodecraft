//! Gemini on Vertex AI end to end against canned replies (#1151): what is sent, where and with
//! which credential, and how whole replies, streams, tool calls, thought signatures and errors
//! read.

use super::super::tests::{Canned, request};
use super::super::vertex::TokenSource;
use super::super::{ApiKey, Endpoint, Message, Tool, validate_vertex_location};
use super::*;
use crate::http::{ChunkSink, Http, HttpRequest, HttpResponse};
use crate::provider::BoxFuture;
use futures::executor::block_on;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

const TOKEN: &str = "ya29.fixture-access-token";
const PROJECT: &str = "nodecraft-test";
const GLOBAL: &str = "https://aiplatform.googleapis.com/v1beta1/projects/nodecraft-test/locations/global/publishers/google/models";

const OK: &str = r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"ok"}]},"finishReason":"STOP"}],
    "usageMetadata":{"promptTokenCount":12,"candidatesTokenCount":3,"thoughtsTokenCount":5,"totalTokenCount":20},"modelVersion":"gemini-3.8-flash"}"#;

/// Hands out one fixed token and counts how often it was dropped.
#[derive(Default)]
struct Fixed {
    forgotten: AtomicUsize,
}

impl TokenSource for Fixed {
    fn bearer(&self) -> BoxFuture<'_, Result<String, ProviderError>> {
        Box::pin(async { Ok(TOKEN.to_owned()) })
    }
    fn forget(&self) {
        self.forgotten.fetch_add(1, Ordering::SeqCst);
    }
}

/// The request's `Authorization` header.
fn bearer(request: &HttpRequest) -> Option<&str> {
    request.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case("authorization")).map(|(_, v)| v.as_str())
}

fn client_with(http: Arc<dyn Http>, tokens: Arc<Fixed>) -> LlmClient {
    LlmClient::new(Endpoint::vertex(PROJECT, "global").unwrap(), http).with_tokens(tokens)
}

fn client(http: Arc<dyn Http>) -> LlmClient {
    client_with(http, Arc::new(Fixed::default()))
}

fn gemini_request() -> ChatRequest {
    let mut r = request();
    r.model = "gemini-3.8-flash".into();
    r
}

fn whole(reply: &str) -> Result<ChatResponse, ProviderError> {
    block_on(client(Canned::new(200, reply)).chat(&gemini_request()))
}

/// Streams `body` back in pieces of `piece` bytes; an error status sends its body whole.
struct Pieces {
    body: Vec<u8>,
    piece: usize,
    status: u16,
    seen: Mutex<Vec<HttpRequest>>,
}

impl Http for Pieces {
    fn send(&self, _request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        Box::pin(async { Err(ProviderError::new(ErrorKind::Server, "only streamed requests are expected")) })
    }
    fn send_streaming<'a>(&'a self, request: HttpRequest, on_chunk: &'a mut ChunkSink<'a>) -> BoxFuture<'a, Result<HttpResponse, ProviderError>> {
        self.seen.lock().unwrap().push(request);
        Box::pin(async move {
            if !(200..300).contains(&self.status) {
                return Ok(HttpResponse { status: self.status, headers: vec![], body: self.body.clone() });
            }
            for chunk in self.body.chunks(self.piece.max(1)) {
                on_chunk(chunk)?;
            }
            Ok(HttpResponse { status: self.status, headers: vec![], body: Vec::new() })
        })
    }
}

/// `chunks` as an SSE body, as `alt=sse` sends them.
fn sse(chunks: &[&str]) -> Vec<u8> {
    chunks.iter().map(|c| format!("data: {c}\r\n\r\n")).collect::<String>().into_bytes()
}

fn streamed_in(chunks: &[&str], piece: usize) -> (Result<ChatResponse, ProviderError>, Vec<String>, Arc<Pieces>) {
    let http = Arc::new(Pieces { body: sse(chunks), piece, status: 200, seen: Mutex::new(vec![]) });
    let mut pieces = Vec::new();
    let reply = block_on(client(http.clone()).chat_stream(&gemini_request(), &mut |t| pieces.push(t.to_owned())));
    (reply, pieces, http)
}

#[test]
fn a_whole_request_goes_to_vertex_with_the_token_as_a_secret_header() {
    let http = Canned::new(200, OK);
    let reply = block_on(client(http.clone()).chat(&gemini_request())).unwrap();
    let sent = http.request();
    assert_eq!(sent.url, format!("{GLOBAL}/gemini-3.8-flash:generateContent"));
    assert_eq!(bearer(&sent), Some(format!("Bearer {TOKEN}").as_str()));
    assert!(sent.secret_headers.contains(&"authorization".to_owned()), "the token is a secret header");
    assert!(!format!("{sent:?}").contains(TOKEN), "Debug never shows the token");
    assert!(!sent.url.contains("key="), "the crate's keyed URL is never used");
    assert_eq!(
        http.body(),
        json!({
            "contents": [{"role": "user", "parts": [{"text": "hi"}, {"inlineData": {"mimeType": "image/png", "data": "UE5H"}}]}],
            "generationConfig": {"temperature": 0.5, "maxOutputTokens": 100},
            "systemInstruction": {"parts": [{"text": "be brief"}]},
        })
    );
    assert_eq!((reply.text.as_str(), &reply.stop), ("ok", &StopReason::EndTurn));
    assert_eq!(reply.message.parts, vec![Part::Text("ok".into())]);
    // Thoughts are billed as output: the reply's tokens are its text and its thinking.
    assert_eq!((reply.usage.input_tokens, reply.usage.output_tokens, reply.usage.cost), (Some(12), Some(8), None));
}

#[test]
fn regional_locations_have_their_own_host_and_bad_ones_are_refused() {
    let regional = Endpoint::vertex(PROJECT, " europe-west4 ").unwrap();
    assert_eq!(
        regional.base_url,
        "https://europe-west4-aiplatform.googleapis.com/v1beta1/projects/nodecraft-test/locations/europe-west4/publishers/google/models"
    );
    assert_eq!((regional.id.as_str(), regional.dialect, &regional.key), ("google-gemini-llm", Dialect::Gemini, &None));
    for good in ["global", "us-central1", "northamerica-northeast1", "europe-west12", "me-central2"] {
        assert!(validate_vertex_location(good).is_ok(), "{good}");
    }
    for bad in [
        "",
        "us",
        "eu",
        "Global",
        "us-central",
        "uscentral1",
        "us-central123",
        "us_central1",
        "us-central1.evil.com",
        "us-central1/x",
        "-central1",
        "us--central1",
    ] {
        let e = Endpoint::vertex(PROJECT, bad).unwrap_err();
        assert_eq!(e.kind, ErrorKind::UnsupportedInput, "{bad}");
        assert_eq!(
            e.message, "set google_cloud_location to global, or to a Google Cloud region that serves the model, such as northamerica-northeast1",
            "errors never echo the value"
        );
    }
    assert!(Endpoint::vertex("Bad Project", "global").is_err());
    assert!(Endpoint::vertex("a/b", "global").is_err());
}

#[test]
fn refused_before_sending() {
    let http = Canned::new(200, OK);
    let mut gif = gemini_request();
    gif.messages[0].parts[1] = Part::Image { mime: "image/gif".into(), bytes: Arc::from(&b"GIF89a"[..]) };
    let e = block_on(client(http.clone()).chat(&gif)).unwrap_err();
    assert_eq!(e.kind, ErrorKind::UnsupportedInput);
    assert!(e.message.contains("GIF") || e.message.contains("gif"), "{e:?}");
    for model in ["gemini-3.8-flash/../../x", "gemini 3", "", "gemini-3.8-flash?alt=json", ".."] {
        let mut r = gemini_request();
        r.model = model.into();
        assert_eq!(block_on(client(http.clone()).chat(&r)).unwrap_err().kind, ErrorKind::UnsupportedInput, "{model:?}");
    }
    let mut hot = gemini_request();
    hot.temperature = Some(2.5);
    assert_eq!(block_on(client(http.clone()).chat(&hot)).unwrap_err().kind, ErrorKind::UnsupportedInput);
    // Express-mode keys aren't taken, and without a service account nothing is sent.
    let keyed = Endpoint { key: Some(ApiKey::new("express")), ..Endpoint::vertex(PROJECT, "global").unwrap() };
    let e = block_on(LlmClient::new(keyed, http.clone()).with_tokens(Arc::new(Fixed::default())).chat(&gemini_request())).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Auth);
    let e = block_on(LlmClient::new(Endpoint::vertex(PROJECT, "global").unwrap(), http.clone()).chat(&gemini_request())).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Auth);
    assert!(http.seen.lock().unwrap().is_empty(), "nothing was sent");
    assert!(block_on(client(http).list_models()).is_err());
}

#[test]
fn pdfs_go_inline() {
    let http = Canned::new(200, OK);
    let mut r = gemini_request();
    r.messages[0].parts = vec![Part::Text("sum up".into()), Part::Document { mime: "application/pdf".into(), bytes: Arc::from(&b"%PDF"[..]) }];
    block_on(client(http.clone()).chat(&r)).unwrap();
    assert_eq!(http.body()["contents"][0]["parts"][1], json!({"inlineData": {"mimeType": "application/pdf", "data": "JVBERg=="}}));
}

fn weather() -> Tool {
    Tool {
        name: "get_weather".into(),
        description: "The weather in a city".into(),
        input_schema: json!({"type": "object", "properties": {"city": {"type": "string"}}, "required": ["city"], "additionalProperties": false}),
        strict: true,
    }
}

/// A Gemini 3 reply: a thought summary, then a signed call (signatures are base64).
const CALLED: &str = r#"{"candidates":[{"content":{"role":"model","parts":[
    {"text":"Looking up the weather.","thought":true},
    {"functionCall":{"id":"call-1","name":"get_weather","args":{"city":"Oslo"}},"thoughtSignature":"c2lnLTE="},
    {"functionCall":{"id":"call-2","name":"get_weather","args":{"city":"Bergen"}}}
  ]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":40,"candidatesTokenCount":20}}"#;

#[test]
fn tool_calls_keep_their_ids_and_signatures_and_go_back_on_their_parts() {
    let http = Canned::new(200, CALLED);
    let mut r = gemini_request();
    r.messages = vec![Message::user("Weather in Oslo and Bergen?")];
    r.tools = vec![weather()];
    let reply = block_on(client(http.clone()).chat(&r)).unwrap();
    assert_eq!(
        http.body()["tools"],
        json!([{"functionDeclarations": [{"name": "get_weather", "description": "The weather in a city", "parametersJsonSchema": weather().input_schema}]}]),
        "the schema goes whole as parametersJsonSchema"
    );
    assert_eq!(reply.stop, StopReason::ToolUse);
    let calls: Vec<(&str, &str, &Value)> = reply.tool_calls().map(|c| (c.id, c.name, c.input)).collect();
    assert_eq!(calls, vec![("call-1", "get_weather", &json!({"city": "Oslo"})), ("call-2", "get_weather", &json!({"city": "Bergen"}))]);
    assert_eq!(
        reply.message.parts,
        vec![
            Part::Opaque { dialect: Dialect::Gemini, block: json!({"text": "Looking up the weather.", "thought": true}) },
            Part::ToolUse { id: "call-1".into(), name: "get_weather".into(), input: json!({"city": "Oslo"}) },
            Part::Opaque { dialect: Dialect::Gemini, block: json!({"signature_of_previous_part": "c2lnLTE="}) },
            Part::ToolUse { id: "call-2".into(), name: "get_weather".into(), input: json!({"city": "Bergen"}) },
        ]
    );
    assert_eq!(reply.text, "", "a thought is not the answer");

    // The next turn: every part goes back as Gemini sent it, the results answer by id and name.
    r.messages.push(reply.message.clone());
    r.messages.push(Message {
        role: Role::User,
        parts: vec![
            Part::ToolResult { id: "call-1".into(), content: "rain, 8 C".into(), is_error: false },
            Part::ToolResult { id: "call-2".into(), content: "no such station".into(), is_error: true },
        ],
    });
    let next = Canned::new(200, OK);
    block_on(client(next.clone()).chat(&r)).unwrap();
    let contents = next.body()["contents"].clone();
    assert_eq!(
        contents[1],
        json!({"role": "model", "parts": [
            {"text": "Looking up the weather.", "thought": true},
            {"functionCall": {"name": "get_weather", "args": {"city": "Oslo"}, "id": "call-1"}, "thoughtSignature": "c2lnLTE="},
            {"functionCall": {"name": "get_weather", "args": {"city": "Bergen"}, "id": "call-2"}},
        ]})
    );
    assert_eq!(
        contents[2],
        json!({"role": "user", "parts": [
            {"functionResponse": {"name": "get_weather", "id": "call-1", "response": {"result": "rain, 8 C"}}},
            {"functionResponse": {"name": "get_weather", "id": "call-2", "response": {"error": "no such station"}}},
        ]})
    );
}

#[test]
fn a_signed_answer_keeps_its_signature_for_the_next_turn() {
    let signed = r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"Hello","thoughtSignature":"c2ln"}]},"finishReason":"STOP"}]}"#;
    let reply = whole(signed).unwrap();
    assert_eq!(reply.text, "Hello");
    let mut r = gemini_request();
    r.messages.push(reply.message);
    r.messages.push(Message::user("again"));
    let http = Canned::new(200, OK);
    block_on(client(http.clone()).chat(&r)).unwrap();
    assert_eq!(http.body()["contents"][1], json!({"role": "model", "parts": [{"text": "Hello", "thoughtSignature": "c2ln"}]}));
    // The same conversation sent to another dialect leaves Gemini's parts out.
    let mut other = r.clone();
    assert!(other.validate(Dialect::Anthropic).is_ok());
    assert_eq!(other.messages[1].parts, vec![Part::Text("Hello".into())]);
}

#[test]
fn calls_from_another_model_carry_googles_placeholder_signature() {
    let mut r = gemini_request();
    r.tools = vec![weather()];
    r.messages = vec![
        Message::user("weather?"),
        Message { role: Role::Assistant, parts: vec![Part::ToolUse { id: "toolu_1".into(), name: "get_weather".into(), input: json!({"city": "Oslo"}) }] },
        Message { role: Role::User, parts: vec![Part::ToolResult { id: "toolu_1".into(), content: "sun".into(), is_error: false }] },
    ];
    let http = Canned::new(200, OK);
    block_on(client(http.clone()).chat(&r)).unwrap();
    let call = &http.body()["contents"][1]["parts"][0];
    assert_eq!(call["functionCall"], json!({"name": "get_weather", "args": {"city": "Oslo"}, "id": "toolu_1"}));
    // Gemini 3 refuses an unsigned call; one it didn't write goes with Google's documented
    // placeholder.
    assert_eq!(call["thoughtSignature"], "skip_thought_signature_validator");
}

#[test]
fn streamed_text_arrives_piece_by_piece_and_reads_whole() {
    let chunks = [
        r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"Thinking.","thought":true}]}}]}"#,
        r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"Hel"}]}}]}"#,
        r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"lo"}]}}]}"#,
        r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"","thoughtSignature":"c2ln"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":7,"candidatesTokenCount":2,"thoughtsTokenCount":4}}"#,
    ];
    for piece in [1, 5, 64, 100_000] {
        let (reply, pieces, http) = streamed_in(&chunks, piece);
        let reply = reply.unwrap();
        assert_eq!(pieces.concat(), "Hello", "piece size {piece}");
        assert_eq!(reply.text, "Hello");
        assert_eq!(
            reply.message.parts,
            vec![
                Part::Opaque { dialect: Dialect::Gemini, block: json!({"text": "Thinking.", "thought": true}) },
                Part::Text("Hello".into()),
                Part::Opaque { dialect: Dialect::Gemini, block: json!({"signature_of_previous_part": "c2ln"}) },
            ],
            "a signature sent alone joins the part before it"
        );
        assert_eq!((reply.usage.input_tokens, reply.usage.output_tokens), (Some(7), Some(6)));
        let sent = http.seen.lock().unwrap()[0].clone();
        assert_eq!(sent.url, format!("{GLOBAL}/gemini-3.8-flash:streamGenerateContent?alt=sse"));
        assert_eq!(bearer(&sent), Some(format!("Bearer {TOKEN}").as_str()));
    }
}

#[test]
fn streamed_tool_calls_and_cut_streams() {
    let call = r#"{"candidates":[{"content":{"role":"model","parts":[{"functionCall":{"id":"c1","name":"get_weather","args":{"city":"Oslo"}},"thoughtSignature":"c2ln"}]},"finishReason":"STOP"}]}"#;
    let (reply, pieces, _) = streamed_in(&[call], 3);
    let reply = reply.unwrap();
    assert!(pieces.is_empty());
    assert_eq!(reply.stop, StopReason::ToolUse);
    assert_eq!(reply.tool_calls().map(|c| c.id).collect::<Vec<_>>(), ["c1"]);
    // A stream that never says how it finished ended early.
    let (cut, _, _) = streamed_in(&[r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"Hel"}]}}]}"#], 4);
    assert_eq!(cut.unwrap_err().kind, ErrorKind::Network);
    // An error inside the stream is Google's error.
    let (failed, _, _) = streamed_in(&[r#"{"error":{"code":503,"message":"The model is overloaded.","status":"UNAVAILABLE"}}"#], 9);
    let e = failed.unwrap_err();
    assert_eq!((e.kind, e.message.as_str()), (ErrorKind::Busy, "The model is overloaded."));
}

#[test]
fn a_stream_with_other_candidates_is_refused_before_the_wire_reads_it() {
    let text = |index: &str| format!(r#"{{"candidates":[{{"index":{index},"content":{{"role":"model","parts":[{{"text":"Hi"}}]}}}}]}}"#);
    let stop = r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"!"}]},"finishReason":"STOP"}]}"#;
    let (fine, _, _) = streamed_in(&[&text("0"), stop], 7);
    assert_eq!(fine.unwrap().text, "Hi!", "candidate 0 named outright is read");
    for hostile in [
        text("1"),
        text("\"0\""),
        r#"{"candidates":[{"content":{"parts":[{"text":"a"}]}},{"index":1,"content":{"parts":[{"text":"b"}]}}]}"#.to_owned(),
        r#"{"candidates":{"0":{}}}"#.to_owned(),
    ] {
        let (refused, pieces, _) = streamed_in(&[&hostile, stop], 7);
        assert_eq!(refused.unwrap_err().kind, ErrorKind::Malformed, "{hostile}");
        assert!(pieces.is_empty(), "nothing of {hostile} is shown");
    }
}

#[test]
fn a_blank_signed_part_keeps_its_signature_where_it_came() {
    // A blank text part is dropped from a later turn; were its signature kept apart from it, the
    // signature would then follow the call before it.
    let reply = whole(
        r#"{"candidates":[{"content":{"role":"model","parts":[{"functionCall":{"id":"c1","name":"get_weather","args":{}}},{"text":"\n","thoughtSignature":"c2ln"}]},"finishReason":"STOP"}]}"#,
    )
    .unwrap();
    let parts = &reply.message.parts;
    assert!(matches!(parts.first(), Some(Part::ToolUse { .. })), "{parts:?}");
    assert_eq!(parts.len(), 2, "{parts:?}");
    let Some(Part::Opaque { dialect: Dialect::Gemini, block }) = parts.get(1) else { panic!("{parts:?}") };
    assert_eq!(block.get("thoughtSignature").and_then(Value::as_str), Some("c2ln"), "the signature stays on its own blank part: {block}");
}

#[test]
fn stop_reasons() {
    let finish = |reason: &str| whole(&format!(r#"{{"candidates":[{{"content":{{"role":"model","parts":[{{"text":"x"}}]}},"finishReason":"{reason}"}}]}}"#));
    assert_eq!(finish("MAX_TOKENS").unwrap().stop, StopReason::MaxTokens);
    for blocked in ["SAFETY", "PROHIBITED_CONTENT", "RECITATION"] {
        assert_eq!(finish(blocked).unwrap_err().kind, ErrorKind::BlockedContent, "{blocked}");
    }
    assert_eq!(finish("MALFORMED_FUNCTION_CALL").unwrap_err().kind, ErrorKind::Malformed);
    assert_eq!(finish("FINISH_REASON_UNSPECIFIED").unwrap().stop, StopReason::Other("FINISH_REASON_UNSPECIFIED".into()));
    let prompt_blocked = whole(r#"{"promptFeedback":{"blockReason":"SAFETY","safetyRatings":[]}}"#).unwrap_err();
    assert_eq!((prompt_blocked.kind, prompt_blocked.message.as_str()), (ErrorKind::BlockedContent, "Google blocked the prompt (SAFETY)"));
    // A reply with no finish reason never ended.
    assert_eq!(whole(r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"x"}]}}]}"#).unwrap_err().kind, ErrorKind::Malformed);
}

#[test]
fn hostile_replies_fail_cleanly() {
    for body in [
        "",
        "not json",
        "[]",
        r#"{"candidates":"x"}"#,
        r#"{"candidates":[7]}"#,
        r#"{"candidates":[{"content":{"parts":"x"}}]}"#,
        r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":7}}]},"finishReason":"STOP"}]}"#,
        r#"{"candidates":[{"content":{"parts":[{"text":7}]},"finishReason":7}]}"#,
        r#"{"candidates":[{"content":{"parts":[{"thoughtSignature":"c2ln"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":-1}}"#,
    ] {
        let _ = whole(body);
        let _ = streamed_in(&[body], 3);
    }
    let many: Vec<String> = (0..=MAX_REPLY_BLOCKS).map(|i| format!(r#"{{"functionCall":{{"id":"c{i}","name":"f","args":{{}}}}}}"#)).collect();
    let body = format!(r#"{{"candidates":[{{"content":{{"parts":[{}]}},"finishReason":"STOP"}}]}}"#, many.join(","));
    assert_eq!(whole(&body).unwrap_err().kind, ErrorKind::Malformed);
}

#[test]
fn errors_map_by_google_status_and_a_refused_token_is_dropped() {
    let failed = |status: u16, body: &str| -> (ProviderError, usize) {
        let tokens = Arc::new(Fixed::default());
        let e = block_on(client_with(Canned::new(status, body), tokens.clone()).chat(&gemini_request())).unwrap_err();
        (e, tokens.forgotten.load(Ordering::SeqCst))
    };
    let (e, forgotten) = failed(401, r#"{"error":{"code":401,"message":"Request had invalid authentication credentials.","status":"UNAUTHENTICATED"}}"#);
    assert_eq!((e.kind, forgotten), (ErrorKind::Auth, 1));
    let (e, forgotten) =
        failed(403, r#"{"error":{"code":403,"message":"Permission denied on resource project nodecraft-test.","status":"PERMISSION_DENIED"}}"#);
    assert_eq!((e.kind, forgotten), (ErrorKind::Auth, 0));
    assert_eq!(failed(429, r#"{"error":{"code":429,"message":"Resource exhausted.","status":"RESOURCE_EXHAUSTED"}}"#).0.kind, ErrorKind::RateLimited);
    assert_eq!(failed(404, r#"{"error":{"code":404,"message":"Publisher Model was not found.","status":"NOT_FOUND"}}"#).0.kind, ErrorKind::NotFound);
    assert_eq!(failed(503, r#"[{"error":{"code":503,"message":"overloaded","status":"UNAVAILABLE"}}]"#).0.kind, ErrorKind::Busy);
    assert_eq!(failed(500, "<html>oops</html>").0.kind, ErrorKind::Server);
    let (long, _) = failed(
        400,
        r#"{"error":{"code":400,"message":"The input token count (1200000) exceeds the maximum number of tokens allowed (1048576).","status":"INVALID_ARGUMENT"}}"#,
    );
    assert_eq!(long.kind, ErrorKind::UnsupportedInput);
    assert_eq!(long, ProviderError::context_limit("The input token count (1200000) exceeds the maximum number of tokens allowed (1048576)."));
    // Should Google ever echo the token, it doesn't leave the client.
    let (echo, _) = failed(400, &format!(r#"{{"error":{{"code":400,"message":"bad header Bearer {TOKEN}","status":"INVALID_ARGUMENT"}}}}"#));
    assert!(!echo.message.contains(TOKEN), "{echo:?}");
    // A Retry-After is kept.
    let http = Canned::with_headers(429, r#"{"error":{"status":"RESOURCE_EXHAUSTED"}}"#, vec![("Retry-After".into(), "7".into())]);
    assert_eq!(block_on(client(http).chat(&gemini_request())).unwrap_err().retry_after_ms, Some(7000));
}
