//! Opt-in live smoke tests against real APIs. They cost a few tokens and never run in CI:
//! `NODECRAFT_LIVE_OPENAI=1 OPENAI_API_KEY=… cargo test -p nodecraft-providers --test live_llm`
//! (likewise `NODECRAFT_LIVE_ANTHROPIC=1 ANTHROPIC_API_KEY=…`, `NODECRAFT_LIVE_OLLAMA=1`,
//! `NODECRAFT_LIVE_BEDROCK=1 BEDROCK_API_KEY=… BEDROCK_REGION=…` (and `_BEDROCK_CONVERSE` for
//! the native Converse API with the same variables), and `NODECRAFT_LIVE_DEEPSEEK`,
//! `_MISTRAL`, `_GROQ`, `_XAI`, and (#1152) `_TOGETHER`, `_MOONSHOT`, `_ZAI`, `_MINIMAX`,
//! `_PERPLEXITY`, `_HYPERBOLIC`, `_MIRA`, `_COHERE` with `<PROVIDER>_API_KEY`, and `NODECRAFT_LIVE_VERTEX=1
//! GOOGLE_CLOUD_KEY_FILE=…` with the `google-gemini-llm` feature).

#![cfg(all(feature = "http", feature = "llm", not(target_arch = "wasm32")))]

use std::sync::Arc;

use nodecraft_providers::ReqwestHttp;
use nodecraft_providers::llm::{ANTHROPIC_DEFAULT_MODEL, ApiKey, ChatRequest, Endpoint, LlmClient, Message};

fn enabled(provider: &str) -> bool {
    std::env::var(format!("NODECRAFT_LIVE_{provider}")).is_ok_and(|v| v == "1")
}

fn ask(model: &str) -> ChatRequest {
    ChatRequest {
        model: model.into(),
        system: None,
        messages: vec![Message::user("Reply with the single word: pong")],
        max_tokens: Some(64),
        temperature: None,
        tools: vec![],
    }
}

#[tokio::test(flavor = "current_thread")]
async fn live_openai() {
    if !enabled("OPENAI") {
        return;
    }
    let key = ApiKey::new(std::env::var("OPENAI_API_KEY").unwrap());
    let client = LlmClient::new(Endpoint::openai(key), Arc::new(ReqwestHttp::new().unwrap()));
    let model = std::env::var("NODECRAFT_LIVE_OPENAI_MODEL").unwrap_or_else(|_| "gpt-4o-mini".into());
    let reply = client.chat_stream(&ask(&model), &mut |_| {}).await.unwrap();
    assert!(reply.text.to_lowercase().contains("pong"), "{reply:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn live_anthropic() {
    if !enabled("ANTHROPIC") {
        return;
    }
    let key = ApiKey::new(std::env::var("ANTHROPIC_API_KEY").unwrap());
    let client = LlmClient::new(Endpoint::anthropic(key), Arc::new(ReqwestHttp::new().unwrap()));
    let reply = client.chat_stream(&ask(ANTHROPIC_DEFAULT_MODEL), &mut |_| {}).await.unwrap();
    assert!(reply.text.to_lowercase().contains("pong"), "{reply:?}");
    assert!(!client.list_models().await.unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn live_ollama() {
    if !enabled("OLLAMA") {
        return;
    }
    let client = LlmClient::new(Endpoint::ollama(None), Arc::new(ReqwestHttp::new().unwrap()));
    let models = client.list_models().await.unwrap();
    let model = models.first().expect("pull a model into Ollama first");
    let reply = client.chat(&ask(model)).await.unwrap();
    assert!(!reply.text.is_empty());
}

#[cfg(feature = "huggingface")]
#[tokio::test(flavor = "current_thread")]
async fn live_huggingface48() {
    use nodecraft_providers::{JobInput, Output, Provider, ProviderJob, Submission};
    if !enabled("HUGGINGFACE") {
        return;
    }
    let key = nodecraft_providers::secrets::Secret::new(&std::env::var("HF_TOKEN").unwrap()).unwrap();
    let provider = nodecraft_providers::huggingface::HuggingFace::new(&key, Arc::new(ReqwestHttp::new().unwrap()));
    let job = ProviderJob {
        model: nodecraft_providers::huggingface::MODEL.into(),
        params: serde_json::Map::from_iter([("max_tokens".into(), serde_json::json!(1024))]),
        inputs: vec![JobInput::Text { role: "prompt".into(), text: "Reply with one word: pong".into() }],
        idempotency_key: "nodecraft-live-huggingface48".into(),
    };
    let Submission::Finished(reply) = provider.submit(&job).await.unwrap() else { panic!("sync") };
    assert!(reply.outputs.iter().any(|output| matches!(output,Output::Text(text) if text.to_lowercase().contains("pong"))));
}

#[cfg(feature = "gemini-llm")]
#[tokio::test(flavor = "current_thread")]
async fn live_gemini44() {
    use nodecraft_providers::{JobInput, Output, Provider, ProviderJob, Submission};
    if !enabled("GEMINI_LLM") {
        return;
    }
    let key = nodecraft_providers::secrets::Secret::new(&std::env::var("GEMINI_API_KEY").unwrap()).unwrap();
    let provider = nodecraft_providers::gemini_llm::GeminiLlm::new(&key, Arc::new(ReqwestHttp::new().unwrap()));
    let job = ProviderJob {
        model: nodecraft_providers::gemini_llm::MODEL.into(),
        params: serde_json::Map::from_iter([("max_tokens".into(), serde_json::json!(1024))]),
        inputs: vec![JobInput::Text { role: "prompt".into(), text: "Reply with one word: pong".into() }],
        idempotency_key: "nodecraft-live-gemini44".into(),
    };
    let Submission::Finished(reply) = provider.submit(&job).await.unwrap() else { panic!("sync") };
    assert!(reply.outputs.iter().any(|output| matches!(output,Output::Text(text) if text.to_lowercase().contains("pong"))));
}

#[tokio::test(flavor = "current_thread")]
async fn live_azure_openai() {
    if !enabled("AZURE_OPENAI") {
        return;
    }
    let key = ApiKey::new(std::env::var("AZURE_OPENAI_API_KEY").unwrap());
    let endpoint = Endpoint::azure_openai(&std::env::var("AZURE_OPENAI_ENDPOINT").unwrap(), key).unwrap();
    let deployment = std::env::var("AZURE_OPENAI_DEPLOYMENT").unwrap();
    let client = LlmClient::new(endpoint, Arc::new(ReqwestHttp::new().unwrap()));
    let reply = client.chat_stream(&ask(&deployment), &mut |_| {}).await.unwrap();
    assert!(!reply.text.trim().is_empty(), "deployment returned no text");
}

/// `NODECRAFT_LIVE_BEDROCK=1 BEDROCK_API_KEY=… BEDROCK_REGION=us-east-1`: one short paid chat
/// on Bedrock's OpenAI-compatible route (#46), streamed and then whole. The key is read only
/// from this test's own variable, never from AWS credential discovery.
#[tokio::test(flavor = "current_thread")]
async fn live_bedrock46() {
    if !enabled("BEDROCK") {
        return;
    }
    let key = ApiKey::new(std::env::var("BEDROCK_API_KEY").unwrap());
    let region = std::env::var("BEDROCK_REGION").unwrap_or_else(|_| "us-east-1".into());
    let model = std::env::var("NODECRAFT_LIVE_BEDROCK_MODEL").unwrap_or_else(|_| "openai.gpt-oss-20b-1:0".into());
    let client = LlmClient::new(Endpoint::bedrock(&region, key).unwrap(), Arc::new(ReqwestHttp::new().unwrap()));
    // Reasoning counts against the cap, so leave room for the answer.
    let request = ChatRequest { max_tokens: Some(1024), ..ask(&model) };
    let streamed = client.chat_stream(&request, &mut |_| {}).await.unwrap();
    assert!(!streamed.text.trim().is_empty(), "{streamed:?}");
    let whole = client.chat(&request).await.unwrap();
    assert!(!whole.text.trim().is_empty(), "{whole:?}");
}

/// `NODECRAFT_LIVE_BEDROCK_CONVERSE=1 BEDROCK_API_KEY=… BEDROCK_REGION=us-east-1`: one short
/// paid chat on Bedrock's native Converse API (#1150), streamed (AWS event stream) and then whole,
/// then one tool call. `NODECRAFT_LIVE_BEDROCK_CONVERSE_MODEL` picks the model or inference
/// profile. The key is read only from this test's own variable.
#[tokio::test(flavor = "current_thread")]
async fn live_bedrock_converse1150() {
    if !enabled("BEDROCK_CONVERSE") {
        return;
    }
    let key = ApiKey::new(std::env::var("BEDROCK_API_KEY").unwrap());
    let region = std::env::var("BEDROCK_REGION").unwrap_or_else(|_| "us-east-1".into());
    let model = std::env::var("NODECRAFT_LIVE_BEDROCK_CONVERSE_MODEL").unwrap_or_else(|_| "us.anthropic.claude-haiku-4-5-20251001-v1:0".into());
    let client = LlmClient::new(Endpoint::bedrock_converse(&region, key).unwrap(), Arc::new(ReqwestHttp::new().unwrap()));
    let request = ChatRequest { max_tokens: Some(256), ..ask(&model) };
    let mut pieces = String::new();
    let streamed = client.chat_stream(&request, &mut |p| pieces.push_str(p)).await.unwrap();
    assert!(!streamed.text.trim().is_empty(), "{streamed:?}");
    assert_eq!(pieces, streamed.text);
    let whole = client.chat(&request).await.unwrap();
    assert!(!whole.text.trim().is_empty(), "{whole:?}");
    let tool = nodecraft_providers::llm::Tool {
        name: "get_weather".into(),
        description: "The current weather in a city".into(),
        input_schema: serde_json::json!({"type":"object","properties":{"city":{"type":"string"}},"required":["city"]}),
        strict: false,
    };
    let request = ChatRequest { messages: vec![Message::user("Use the get_weather tool for Oslo.")], tools: vec![tool], max_tokens: Some(512), ..ask(&model) };
    let called = client.chat_stream(&request, &mut |_| {}).await.unwrap();
    assert!(called.tool_calls().any(|c| c.name == "get_weather"), "{called:?}");
}

/// `NODECRAFT_LIVE_BEDROCK_SIGV4=1 BEDROCK_AWS_ACCESS_KEY_ID=… BEDROCK_AWS_SECRET_ACCESS_KEY=…
/// BEDROCK_REGION=us-east-1` (and `BEDROCK_AWS_SESSION_TOKEN=…` for temporary credentials): one
/// short paid Converse chat signed with SigV4 (#1163), streamed and then whole, then one on the
/// OpenAI-compatible route. The credentials are read only from this test's own variables.
#[tokio::test(flavor = "current_thread")]
async fn live_bedrock_sigv4_1163() {
    if !enabled("BEDROCK_SIGV4") {
        return;
    }
    let var = |name: &str| std::env::var(name).unwrap();
    let token = std::env::var("BEDROCK_AWS_SESSION_TOKEN").ok();
    let credentials =
        nodecraft_providers::aws::AwsCredentials::new(&var("BEDROCK_AWS_ACCESS_KEY_ID"), &var("BEDROCK_AWS_SECRET_ACCESS_KEY"), token.as_deref()).unwrap();
    let auth = nodecraft_providers::llm::BedrockAuth::Aws(credentials);
    let region = std::env::var("BEDROCK_REGION").unwrap_or_else(|_| "us-east-1".into());
    let model = std::env::var("NODECRAFT_LIVE_BEDROCK_CONVERSE_MODEL").unwrap_or_else(|_| "us.anthropic.claude-haiku-4-5-20251001-v1:0".into());
    let http = Arc::new(ReqwestHttp::new().unwrap());
    let client = LlmClient::bedrock_converse(&region, auth.clone(), http.clone()).unwrap();
    let request = ChatRequest { max_tokens: Some(256), ..ask(&model) };
    let streamed = client.chat_stream(&request, &mut |_| {}).await.unwrap();
    assert!(!streamed.text.trim().is_empty(), "{streamed:?}");
    let whole = client.chat(&request).await.unwrap();
    assert!(!whole.text.trim().is_empty(), "{whole:?}");
    let model = std::env::var("NODECRAFT_LIVE_BEDROCK_MODEL").unwrap_or_else(|_| "openai.gpt-oss-20b-1:0".into());
    let client = LlmClient::bedrock_chat(&region, auth, http).unwrap();
    let openai = client.chat(&ChatRequest { max_tokens: Some(1024), ..ask(&model) }).await.unwrap();
    assert!(!openai.text.trim().is_empty(), "{openai:?}");
}

/// `NODECRAFT_LIVE_DEEPSEEK=1 DEEPSEEK_API_KEY=…`, `NODECRAFT_LIVE_MISTRAL=1 MISTRAL_API_KEY=…`,
/// `NODECRAFT_LIVE_GROQ=1 GROQ_API_KEY=…`, `NODECRAFT_LIVE_XAI=1 XAI_API_KEY=…` (#1122): one short
/// paid chat each, streamed and then whole, on a catalog model (or `NODECRAFT_LIVE_<P>_MODEL`).
async fn live_vendor(provider: &str, endpoint: fn(ApiKey) -> Endpoint, default_model: &str) {
    if !enabled(provider) {
        return;
    }
    let key = ApiKey::new(std::env::var(format!("{provider}_API_KEY")).unwrap());
    let model = std::env::var(format!("NODECRAFT_LIVE_{provider}_MODEL")).unwrap_or_else(|_| default_model.into());
    let client = LlmClient::new(endpoint(key), Arc::new(ReqwestHttp::new().unwrap()));
    // Reasoning counts against the cap, so leave room for the answer.
    let request = ChatRequest { max_tokens: Some(1024), ..ask(&model) };
    let streamed = client.chat_stream(&request, &mut |_| {}).await.unwrap();
    assert!(!streamed.text.trim().is_empty(), "{streamed:?}");
    let whole = client.chat(&request).await.unwrap();
    assert!(!whole.text.trim().is_empty(), "{whole:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn live_deepseek() {
    live_vendor("DEEPSEEK", Endpoint::deepseek, "deepseek-flash").await;
}

#[tokio::test(flavor = "current_thread")]
async fn live_mistral() {
    live_vendor("MISTRAL", Endpoint::mistral, "mistral-small-2603").await;
}

#[tokio::test(flavor = "current_thread")]
async fn live_groq() {
    live_vendor("GROQ", Endpoint::groq, "openai/gpt-oss-20b").await;
}

#[tokio::test(flavor = "current_thread")]
async fn live_xai() {
    live_vendor("XAI", Endpoint::xai, "grok-4.3").await;
}

// More key-only providers (#1152): `NODECRAFT_LIVE_<P>=1 <P>_API_KEY=…`, one short paid chat each.

#[tokio::test(flavor = "current_thread")]
async fn live_together() {
    live_vendor("TOGETHER", Endpoint::together, "zai-org/GLM-5.3-Flash").await;
}

#[tokio::test(flavor = "current_thread")]
async fn live_moonshot() {
    live_vendor("MOONSHOT", Endpoint::moonshot, "kimi-k3.1-pro").await;
}

#[tokio::test(flavor = "current_thread")]
async fn live_zai() {
    live_vendor("ZAI", Endpoint::zai, "glm-5.3-flash").await;
}

#[tokio::test(flavor = "current_thread")]
async fn live_minimax() {
    live_vendor("MINIMAX", Endpoint::minimax, "MiniMax-M3.1-Flash").await;
}

#[tokio::test(flavor = "current_thread")]
async fn live_perplexity() {
    live_vendor("PERPLEXITY", Endpoint::perplexity, "sonar").await;
}

#[tokio::test(flavor = "current_thread")]
async fn live_hyperbolic() {
    live_vendor("HYPERBOLIC", Endpoint::hyperbolic, "deepseek-v4.1-flash").await;
}

#[tokio::test(flavor = "current_thread")]
async fn live_mira() {
    live_vendor("MIRA", Endpoint::mira, "openai/gpt-4o-mini").await;
}

#[tokio::test(flavor = "current_thread")]
async fn live_cohere() {
    live_vendor("COHERE", Endpoint::cohere, "command-r-08-2024").await;
}

/// `NODECRAFT_LIVE_VERTEX=1 GOOGLE_CLOUD_KEY_FILE=/path/to/key.json cargo test -p
/// nodecraft-providers --features google-gemini-llm --test live_llm live_vertex1151`: Gemini chat
/// on Vertex AI (#1151) as a service account, on the global endpoint unless
/// `GOOGLE_CLOUD_LOCATION` names a region: one short paid chat streamed and then whole, then a tool
/// call answered in a second turn, so the call's thought signature goes back.
/// `NODECRAFT_LIVE_VERTEX_MODEL` picks the model. The key file is read only from this test's own
/// variable.
#[cfg(feature = "google-gemini-llm")]
#[tokio::test(flavor = "current_thread")]
async fn live_vertex1151() {
    use nodecraft_providers::llm::{Part, Role};
    if !enabled("VERTEX") {
        return;
    }
    let path = std::env::var("GOOGLE_CLOUD_KEY_FILE").expect("the path of a service-account key file");
    let secret = nodecraft_providers::google_cloud::compact(&std::fs::read_to_string(path).unwrap()).unwrap();
    let location = std::env::var("GOOGLE_CLOUD_LOCATION").unwrap_or_else(|_| "global".into());
    let http = Arc::new(ReqwestHttp::new().unwrap());
    let client = LlmClient::vertex(&secret, &location, http, nodecraft_providers::google_cloud::system_clock()).unwrap();
    let model = std::env::var("NODECRAFT_LIVE_VERTEX_MODEL").unwrap_or_else(|_| "gemini-3.8-flash".into());
    let request = ChatRequest { max_tokens: Some(1024), ..ask(&model) };
    let mut pieces = String::new();
    let streamed = client.chat_stream(&request, &mut |p| pieces.push_str(p)).await.unwrap();
    assert!(streamed.text.to_lowercase().contains("pong"), "{streamed:?}");
    assert_eq!(pieces, streamed.text);
    let whole = client.chat(&request).await.unwrap();
    assert!(!whole.text.trim().is_empty(), "{whole:?}");
    let tool = nodecraft_providers::llm::Tool {
        name: "get_weather".into(),
        description: "The current weather in a city".into(),
        input_schema: serde_json::json!({"type":"object","properties":{"city":{"type":"string"}},"required":["city"]}),
        strict: false,
    };
    let mut request =
        ChatRequest { messages: vec![Message::user("Use the get_weather tool for Oslo.")], tools: vec![tool], max_tokens: Some(1024), ..ask(&model) };
    let called = client.chat_stream(&request, &mut |_| {}).await.unwrap();
    let results: Vec<Part> = called.tool_calls().map(|c| Part::ToolResult { id: c.id.to_owned(), content: "rain, 8 C".into(), is_error: false }).collect();
    assert!(called.tool_calls().any(|c| c.name == "get_weather"), "{called:?}");
    request.messages.push(called.message.clone());
    request.messages.push(Message { role: Role::User, parts: results });
    let answered = client.chat(&request).await.unwrap();
    assert!(!answered.text.trim().is_empty(), "{answered:?}");
}
