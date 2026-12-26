//! `keys.test` (#237): checks a stored key with a request that costs nothing.
//!
//! Each provider NodeCraft knows a free check for gets one GET on its own API: a model list, or an
//! account or balance endpoint. The answer is classified here, from the HTTP status alone, so it
//! doesn't depend on any adapter's or client library's error mapping:
//! - **verified**: the endpoint needs a valid key, and it answered;
//! - **unverifiable**: the provider has no free check (or, like Ollama and LM Studio, takes no key
//!   at all), and nothing is sent;
//! - **rejected**: 401 (or Google's `API_KEY_INVALID`), an error of kind `Authentication`; a 403
//!   is too, worded as rejected or not allowed, since a valid key can lack access.
//!
//! The key goes to the endpoint's origin only: it is a secret header ([`HttpRequest::secret_header`])
//! and redirects are never followed ([`Http::send_no_redirect`]). It comes from the key store alone,
//! never the environment, and is never logged or put in an error. Reply bodies are never quoted,
//! since some providers echo part of a rejected key.

use std::sync::Arc;

use nodecraft_exec::driver::Runtime;
use nodecraft_providers::http::{Http, HttpRequest, HttpResponse};
use nodecraft_types::{Error, ErrorKind};
use serde_json::{Value, json};

use crate::secrets::{Account, Secret};

/// How long one check may take.
pub const TEST_TIMEOUT_MS: u64 = 20_000;
/// The largest reply read (OpenRouter's whole model list fits).
const MAX_REPLY_BYTES: usize = 8 * 1024 * 1024;

/// What a check found out about a key that wasn't rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyCheck {
    /// The provider accepted the key.
    Verified,
    /// The key can't be confirmed this way; why, in words for a person.
    Unverifiable(&'static str),
}

impl KeyCheck {
    /// The `keys.test` result: `{result: "verified"}` or `{result: "unverifiable", reason}`.
    pub fn to_json(&self) -> Value {
        match self {
            Self::Verified => json!({"result": "verified"}),
            Self::Unverifiable(reason) => json!({"result": "unverifiable", "reason": reason}),
        }
    }
}

/// Where a host runs checks: an async runtime and the HTTP client runs use. The desktop app hands
/// its run host's to the keychain worker ([`crate::secrets::KeyWorker::spawn_with_tests`]).
#[derive(Clone)]
pub struct KeyTestHost {
    pub runtime: Arc<dyn Runtime>,
    pub http: Arc<dyn Http>,
    /// The provider settings as they are now, read at each check, so a key set up for a custom
    /// base URL (#960) is never sent to the provider's own API. `None` where the host has no
    /// settings (tests): no account counts as redirected.
    pub providers: Option<ProviderSettingsSource>,
}

/// Reads the provider settings for [`KeyTestHost::providers`]: one or more views (such as the
/// settings loaded at startup and the file as it is now). An account any view marks as set up
/// for a custom base URL is redirected.
pub type ProviderSettingsSource = Arc<dyn Fn() -> Vec<crate::settings::ProviderSettings> + Send + Sync>;

/// What `keys.test` answers for a key set up for a custom base URL: nothing is sent.
pub const REDIRECTED: &str =
    "this key is set up for a custom base URL, so NodeCraft doesn't send it to the provider's own API to check it; a run shows whether the server accepts it";

/// The custom base URL `account`'s key is set up for, by `host`'s settings, when there is exactly
/// one to check it at (#962): every view must redirect the account to the same usable one, so a
/// check never goes where a run wouldn't. A view that doesn't redirect it (a hand edit runs
/// don't follow yet, or a reset the file didn't take) means no check: [`redirected`] still keeps
/// the key from the provider's own API.
pub fn redirected_to(host: &KeyTestHost, account: &Account) -> Option<nodecraft_providers::base_url::BaseUrl> {
    let views = host.providers.as_ref()?();
    let mut found: Option<nodecraft_providers::base_url::BaseUrl> = None;
    for view in &views {
        let url = crate::custom_endpoints::account_base_url(view, account.as_str())?;
        match &found {
            Some(seen) if seen.as_str() != url.as_str() => return None,
            Some(_) => {}
            None => found = Some(url),
        }
    }
    found
}

/// Whether `account`'s key is set up for a custom base URL, by `host`'s settings.
pub fn redirected(host: &KeyTestHost, account: &Account) -> bool {
    host.providers.as_ref().is_some_and(|read| read().iter().any(|view| crate::custom_endpoints::account_redirected(view, account.as_str())))
}

/// A free request that needs the key.
struct Probe {
    /// The provider's name, for messages.
    provider: &'static str,
    url: &'static str,
    /// The header carrying the key, and what comes before the key in it.
    header: &'static str,
    scheme: &'static str,
    extra: &'static [(&'static str, &'static str)],
    /// What a 2xx answer means.
    success: KeyCheck,
}

const LOCAL: &str = "this local server takes requests without a key, so there is nothing to check";
const NO_CHECK: &str = "NodeCraft knows no free request that checks this provider's key";

const fn probe(provider: &'static str, url: &'static str, header: &'static str, scheme: &'static str) -> Probe {
    Probe { provider, url, header, scheme, extra: &[], success: KeyCheck::Verified }
}

/// The account of the provider's own key, for one of its named keys (#1272): they are checked alike.
fn own(account: &Account) -> &str {
    crate::named_keys::split_account(account.as_str()).map_or(account.as_str(), |(own, _)| own)
}

/// The check for `account`, or why there is none.
fn plan(account: &Account) -> Result<Probe, &'static str> {
    Ok(match own(account) {
        "openai" => probe("OpenAI", "https://api.openai.com/v1/models", "Authorization", "Bearer "),
        "anthropic" => {
            Probe { extra: &[("anthropic-version", "2023-06-01")], ..probe("Anthropic", "https://api.anthropic.com/v1/models?limit=1", "x-api-key", "") }
        }
        "gemini" => probe("Google AI", "https://generativelanguage.googleapis.com/v1beta/models?pageSize=1", "x-goog-api-key", ""),
        "replicate" => probe("Replicate", "https://api.replicate.com/v1/account", "Authorization", "Bearer "),
        "stability" => probe("Stability AI", "https://api.stability.ai/v1/user/balance", "Authorization", "Bearer "),
        // The voice list the app already reads (#670).
        "elevenlabs" => probe("ElevenLabs", "https://api.elevenlabs.io/v2/voices?page_size=1&include_total_count=false", "xi-api-key", ""),
        "tripo" => probe("Tripo", "https://openapi.tripo3d.ai/v3/account/balance", "Authorization", "Bearer "),
        "meshy" => probe("Meshy", "https://api.meshy.ai/openapi/v1/balance", "Authorization", "Bearer "),
        // The Soul ID list the adapter already reads (#180).
        "higgsfield" => probe("Higgsfield", "https://api.higgsfield.ai/v1/custom-references/list?page=1&page_size=1", "Authorization", "Key "),
        // The key's own details (its limits and usage); the model list answers without a key.
        "openrouter" => probe("OpenRouter", "https://openrouter.ai/api/v1/key", "Authorization", "Bearer "),
        "ollama" | "lmstudio" => return Err(LOCAL),
        _ => return Err(NO_CHECK),
    })
}

/// The check for `account`'s key at its custom base URL `base` (#962): the model list an
/// OpenAI- or Anthropic-compatible server answers, or the provider's own check, at the address runs
/// use. Free; `None` where there is no such check below that address.
fn plan_at(account: &Account, base: &nodecraft_providers::base_url::BaseUrl) -> Option<(Probe, String)> {
    match own(account) {
        "litellm" => Some((probe("the LiteLLM server", "", "Authorization", "Bearer "), base.join("models"))),
        "openai" => Some((probe("the custom server", "", "Authorization", "Bearer "), base.join("models"))),
        "anthropic" => {
            Some((Probe { extra: &[("anthropic-version", "2023-06-01")], ..probe("the custom server", "", "x-api-key", "") }, base.join("models?limit=1")))
        }
        name => {
            let probe = plan(account).ok()?;
            let url = crate::custom_endpoints::at_base(name, probe.url, base)?;
            Some((Probe { provider: "the custom server", ..probe }, url))
        }
    }
}

/// The key check for a ComfyUI server's token.
const COMFY: Probe = probe("the ComfyUI server", "", "Authorization", "Bearer ");
const COMFY_GONE: &str = "no ComfyUI server in settings has this address, so there is nowhere to check its token";
const COMFY_OPEN: &str = "the server answers without a token too, so it doesn't check this one";
const COMFY_UNSURE: &str = "the server answered, but NodeCraft couldn't tell whether it checks tokens";
/// How long the ComfyUI check's second request, without the token, may take.
const BARE_TIMEOUT_MS: u64 = 4_000;
const COMFY_IN_CLEAR: &str =
    "this server's address starts with http://, so NodeCraft doesn't send its token there; use an https:// address, or allow it in the ComfyUI servers panel";

/// Whether `account` is a ComfyUI server's token.
pub fn is_comfy(account: &Account) -> bool {
    account.as_str().starts_with("comfyui:")
}

/// The address of the server in `host`'s settings whose token `account` is, or why its token
/// can't be checked. The token goes only where a run would send it, so every view that has the
/// server must let it go there.
fn comfy_url(host: &KeyTestHost, account: &Account) -> Result<nodecraft_providers::base_url::ServerUrl, &'static str> {
    let views = host.providers.as_ref().ok_or(NO_CHECK)?();
    let mut found = Err(COMFY_GONE);
    for view in &views {
        let here = view.comfy_servers().into_iter().filter(|server| !server.is_cloud()).filter_map(|server| {
            let url = nodecraft_providers::base_url::ServerUrl::parse(&server.url).ok()?;
            Account::server("comfyui", &server.url).is_ok_and(|own| own == *account).then_some((url, server.allow_insecure_token))
        });
        let here: Vec<_> = here.collect();
        if here.is_empty() {
            continue;
        }
        let Some((url, _)) = here.into_iter().find(|(url, allowed)| *allowed || url.may_send_key()) else { return Err(COMFY_IN_CLEAR) };
        found = found.or(Ok(url));
    }
    found
}

/// Checks a ComfyUI server's token with its status request (`/system_stats`), sent with the
/// token and, when that is accepted, without it: a server that answers both ignores tokens.
pub async fn check_comfy(account: &Account, key: &Secret, host: &KeyTestHost) -> Result<KeyCheck, Error> {
    let url = match comfy_url(host, account) {
        Ok(url) => url.join("system_stats"),
        Err(why) => return Ok(KeyCheck::Unverifiable(why)),
    };
    send(&COMFY, &url, key, host.http.as_ref()).await?;
    // Short, so both requests fit in the time a caller waits for one check.
    let bare = HttpRequest::get(&url).timeout_ms(BARE_TIMEOUT_MS).max_response_bytes(MAX_REPLY_BYTES);
    Ok(match host.http.send_no_redirect(bare).await {
        Ok(response) if matches!(response.status, 401 | 403) => KeyCheck::Verified,
        Ok(response) if response.is_success() => KeyCheck::Unverifiable(COMFY_OPEN),
        _ => KeyCheck::Unverifiable(COMFY_UNSURE),
    })
}

/// Checks `key`, stored for `account`, over `http`. Costs nothing: a provider with no free check
/// is answered unverifiable without a request.
pub async fn check(account: &Account, key: &Secret, http: &dyn Http) -> Result<KeyCheck, Error> {
    let probe = match plan(account) {
        Ok(probe) => probe,
        Err(why) => return Ok(KeyCheck::Unverifiable(why)),
    };
    send(&probe, probe.url, key, http).await
}

/// Checks `key` at the custom base URL `base` its account is set up for (#962), as a run sends
/// it there. The key goes to that server only, as in a run; [`REDIRECTED`] when there is no such
/// check for the account.
pub async fn check_at(account: &Account, key: &Secret, base: &nodecraft_providers::base_url::BaseUrl, http: &dyn Http) -> Result<KeyCheck, Error> {
    let Some((probe, url)) = plan_at(account, base) else { return Ok(KeyCheck::Unverifiable(REDIRECTED)) };
    send(&probe, &url, key, http).await
}

async fn send(probe: &Probe, url: &str, key: &Secret, http: &dyn Http) -> Result<KeyCheck, Error> {
    let mut request = HttpRequest::get(url)
        .timeout_ms(TEST_TIMEOUT_MS)
        .max_response_bytes(MAX_REPLY_BYTES)
        .secret_header(probe.header, format!("{}{}", probe.scheme, key.expose()));
    for (name, value) in probe.extra {
        request = request.header(*name, *value);
    }
    let response = http.send_no_redirect(request).await.map_err(|e| {
        let kind = if e.kind == nodecraft_providers::ErrorKind::Timeout { ErrorKind::Timeout } else { ErrorKind::Network };
        // A transport's message names the URL, never a header; scrub it anyway.
        let why: String = e.message.replace(key.expose(), "…").chars().take(200).collect();
        Error::new(kind, format!("couldn't reach {}: {why}", probe.provider))
    })?;
    classify(probe, &response)
}

/// What an answer says about the key, from its status (and Google's reason for a 400).
fn classify(probe: &Probe, response: &HttpResponse) -> Result<KeyCheck, Error> {
    let (provider, status) = (probe.provider, response.status);
    match status {
        200..=299 => match serde_json::from_slice::<serde::de::IgnoredAny>(&response.body) {
            Ok(_) => Ok(probe.success.clone()),
            Err(_) => Err(Error::new(ErrorKind::Network, format!("{provider} answered with something that isn't its API; check your network"))),
        },
        401 => Err(rejected(provider, status)),
        // A valid key can be refused here too: a region, a disabled API, scoped permissions.
        403 => Err(Error::new(ErrorKind::Authentication, format!("rejected or not allowed: {provider} refused this key or what it may do (HTTP 403)"))),
        // Google answers a key it doesn't know with 400 and this reason.
        400 if contains(&response.body, b"API_KEY_INVALID") => Err(rejected(provider, status)),
        300..=399 => Err(Error::new(ErrorKind::Network, format!("{provider} redirected the check (HTTP {status}); the key wasn't sent on"))),
        429 => Err(Error::new(ErrorKind::Busy, format!("{provider} is rate limiting requests; try again shortly"))),
        500..=599 => Err(Error::new(ErrorKind::Network, format!("{provider} couldn't check the key (HTTP {status}); try again later"))),
        _ => Err(Error::new(ErrorKind::Network, format!("{provider} couldn't check the key (HTTP {status})"))),
    }
}

fn rejected(provider: &str, status: u16) -> Error {
    Error::new(ErrorKind::Authentication, format!("rejected: {provider} refused this key (HTTP {status})"))
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_providers::BoxFuture;
    use nodecraft_providers::ProviderError;
    use std::sync::Mutex;

    /// Answers every request with one canned reply and keeps what was sent.
    struct Fixture {
        reply: Result<HttpResponse, ProviderError>,
        sent: Mutex<Vec<HttpRequest>>,
    }

    impl Fixture {
        fn status(status: u16, body: &str) -> Self {
            Self { reply: Ok(HttpResponse { status, headers: vec![], body: body.as_bytes().to_vec() }), sent: Mutex::new(vec![]) }
        }
    }

    impl Http for Fixture {
        fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
            panic!("a key check must never follow redirects")
        }
        fn send_no_redirect(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
            self.sent.lock().unwrap().push(request);
            let reply = self.reply.clone();
            Box::pin(async move { reply })
        }
    }

    const KEY: &str = "sk-test-abcdefghij1234";

    fn run(account: &str, http: &Fixture) -> Result<KeyCheck, Error> {
        futures::executor::block_on(check(&Account::new(account).unwrap(), &Secret::new(KEY).unwrap(), http))
    }

    /// A key for a custom endpoint is checked there, or not at all where the check isn't below the
    /// address the endpoint stands in for (#1271).
    #[test]
    fn a_key_for_a_custom_endpoint_is_checked_there_or_not_at_all() {
        let base = nodecraft_providers::base_url::BaseUrl::parse("https://gateway.example/there").unwrap();
        for (account, url) in [
            ("replicate", Some("https://gateway.example/there/account")),
            ("gemini", Some("https://gateway.example/there/models?pageSize=1")),
            ("elevenlabs", Some("https://gateway.example/there/v2/voices?page_size=1&include_total_count=false")),
            ("tripo", Some("https://gateway.example/there/v3/account/balance")),
            ("stability", None),
            ("deepseek", None),
            ("bedrock", None),
        ] {
            let http = Fixture::status(200, "{}");
            let answer = futures::executor::block_on(check_at(&Account::new(account).unwrap(), &Secret::new(KEY).unwrap(), &base, &http)).unwrap();
            let sent: Vec<String> = http.sent.lock().unwrap().iter().map(|request| request.url.clone()).collect();
            assert_eq!(sent, Vec::from_iter(url.map(str::to_owned)), "{account}");
            assert_eq!(answer, if url.is_some() { KeyCheck::Verified } else { KeyCheck::Unverifiable(REDIRECTED) }, "{account}");
        }
    }

    #[test]
    fn an_accepted_key_is_verified_and_goes_only_to_the_providers_origin() {
        for (account, url, header, value) in [
            ("openai", "https://api.openai.com/v1/models", "authorization", format!("Bearer {KEY}")),
            ("anthropic", "https://api.anthropic.com/v1/models?limit=1", "x-api-key", KEY.to_owned()),
            ("gemini", "https://generativelanguage.googleapis.com/v1beta/models?pageSize=1", "x-goog-api-key", KEY.to_owned()),
            ("replicate", "https://api.replicate.com/v1/account", "authorization", format!("Bearer {KEY}")),
            ("stability", "https://api.stability.ai/v1/user/balance", "authorization", format!("Bearer {KEY}")),
            ("elevenlabs", "https://api.elevenlabs.io/v2/voices?page_size=1&include_total_count=false", "xi-api-key", KEY.to_owned()),
            ("tripo", "https://openapi.tripo3d.ai/v3/account/balance", "authorization", format!("Bearer {KEY}")),
            ("meshy", "https://api.meshy.ai/openapi/v1/balance", "authorization", format!("Bearer {KEY}")),
            ("higgsfield", "https://api.higgsfield.ai/v1/custom-references/list?page=1&page_size=1", "authorization", format!("Key {KEY}")),
            ("openrouter", "https://openrouter.ai/api/v1/key", "authorization", format!("Bearer {KEY}")),
        ] {
            let http = Fixture::status(200, r#"{"data": []}"#);
            assert_eq!(run(account, &http), Ok(KeyCheck::Verified), "{account}");
            let sent = http.sent.lock().unwrap();
            let [request] = sent.as_slice() else { panic!("{account}: one request, got {}", sent.len()) };
            assert_eq!(request.method, nodecraft_providers::http::HttpMethod::Get, "{account}");
            assert_eq!(request.url, url);
            // The key travels in exactly one header, marked secret so it never crosses origins.
            let carrying: Vec<_> = request.headers.iter().filter(|(_, v)| v.contains(KEY)).collect();
            assert_eq!(carrying.len(), 1, "{account}");
            assert!(carrying[0].0.eq_ignore_ascii_case(header) && carrying[0].1 == value, "{account}");
            assert!(request.secret_headers.contains(&header.to_owned()), "{account}");
            assert!(!request.url.contains(KEY) && request.body.is_empty());
        }
        let http = Fixture::status(200, "{}");
        run("anthropic", &http).unwrap();
        assert!(http.sent.lock().unwrap()[0].headers.contains(&("anthropic-version".into(), "2023-06-01".into())));
    }

    /// A key set up for a custom base URL is checked at that server's model list (#962), with the
    /// header its dialect takes, and nowhere else.
    #[test]
    fn a_key_for_a_custom_server_is_checked_there() {
        let base = nodecraft_providers::base_url::BaseUrl::parse("https://gateway.example/v1").unwrap();
        for (account, url, header) in
            [("openai", "https://gateway.example/v1/models", "authorization"), ("anthropic", "https://gateway.example/v1/models?limit=1", "x-api-key")]
        {
            let http = Fixture::status(200, r#"{"data": []}"#);
            let checked = futures::executor::block_on(check_at(&Account::new(account).unwrap(), &Secret::new(KEY).unwrap(), &base, &http));
            assert_eq!(checked, Ok(KeyCheck::Verified), "{account}");
            let sent = http.sent.lock().unwrap();
            let [request] = sent.as_slice() else { panic!("{account}") };
            assert_eq!(request.url, url);
            assert!(request.secret_headers.contains(&header.to_owned()), "{account}");
        }
        // A rejection names the server, not the provider's own API.
        let http = Fixture::status(401, "{}");
        let rejected = futures::executor::block_on(check_at(&Account::new("openai").unwrap(), &Secret::new(KEY).unwrap(), &base, &http)).unwrap_err();
        assert!(rejected.message.contains("the custom server"), "{rejected:?}");
        // An account none of whose providers take a base URL isn't sent anywhere.
        let http = Fixture::status(200, "{}");
        let other = futures::executor::block_on(check_at(&Account::new("bedrock").unwrap(), &Secret::new(KEY).unwrap(), &base, &http));
        assert_eq!(other, Ok(KeyCheck::Unverifiable(REDIRECTED)));
        assert!(http.sent.lock().unwrap().is_empty());
    }

    #[test]
    fn a_provider_without_a_free_check_is_unverifiable() {
        // Nothing is sent where there is nothing free to ask.
        for (account, why) in [
            ("ollama", LOCAL),
            ("lmstudio", LOCAL),
            ("fal", NO_CHECK),
            ("magnific", NO_CHECK),
            ("kling", NO_CHECK),
            // bedrock-runtime has no OpenAI model list, and its other routes need a Region (#46).
            ("bedrock", NO_CHECK),
            // AWS access keys only sign requests (#1163); nothing free checks them.
            ("bedrock:aws-access-key-id", NO_CHECK),
            ("bedrock:aws-secret-access-key", NO_CHECK),
            ("bedrock:aws-session-token", NO_CHECK),
            ("google-cloud", NO_CHECK),
            ("comfyui:gpu-box:8188", NO_CHECK),
        ] {
            let http = Fixture::status(500, "");
            assert_eq!(run(account, &http), Ok(KeyCheck::Unverifiable(why)), "{account}");
            assert!(http.sent.lock().unwrap().is_empty(), "{account}");
        }
        assert_eq!(KeyCheck::Verified.to_json(), json!({"result": "verified"}));
        assert_eq!(KeyCheck::Unverifiable(NO_CHECK).to_json()["result"], "unverifiable");
    }

    /// A ComfyUI server (or the proxy in front of it): takes `accepts`, and answers requests
    /// without a token with `bare`.
    struct ComfyFake {
        accepts: &'static str,
        bare: u16,
        sent: Mutex<Vec<HttpRequest>>,
    }

    impl Http for ComfyFake {
        fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
            panic!("a key check must never follow redirects")
        }
        fn send_no_redirect(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
            let status = match request.headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("authorization")) {
                Some((_, value)) if *value == format!("Bearer {}", self.accepts) => 200,
                Some(_) if self.bare == 200 => 200,
                Some(_) => 401,
                None => self.bare,
            };
            self.sent.lock().unwrap().push(request);
            Box::pin(async move { Ok(HttpResponse { status, headers: vec![], body: br#"{"system": {}}"#.to_vec() }) })
        }
    }

    struct NoRuntime;
    impl Runtime for NoRuntime {
        fn spawn(&self, _: nodecraft_exec::driver::TaskFuture<()>) {}
        fn now_ms(&self) -> u64 {
            0
        }
        fn sleep(&self, _: u64) -> nodecraft_exec::driver::TaskFuture<()> {
            Box::pin(async {})
        }
    }

    /// Checks `account`'s token against one configured server, and returns what was asked.
    fn comfy(account: &str, server: crate::settings::ComfyServer, accepts: &'static str, bare: u16) -> (Result<KeyCheck, Error>, Vec<HttpRequest>) {
        comfy_views(account, vec![vec![server]], accepts, bare)
    }

    /// As [`comfy`], with the servers of each view of the settings.
    fn comfy_views(
        account: &str,
        views: Vec<Vec<crate::settings::ComfyServer>>,
        accepts: &'static str,
        bare: u16,
    ) -> (Result<KeyCheck, Error>, Vec<HttpRequest>) {
        let http = Arc::new(ComfyFake { accepts, bare, sent: Mutex::default() });
        let views: Vec<_> = views.into_iter().map(|comfyui| crate::settings::ProviderSettings { comfyui, ..Default::default() }).collect();
        let host = KeyTestHost { runtime: Arc::new(NoRuntime), http: http.clone(), providers: Some(Arc::new(move || views.clone())) };
        let checked = futures::executor::block_on(check_comfy(&Account::new(account).unwrap(), &Secret::new(KEY).unwrap(), &host));
        let sent = http.sent.lock().unwrap().clone();
        (checked, sent)
    }

    #[test]
    fn a_comfyui_token_is_checked_at_its_own_server() {
        use crate::settings::ComfyServer;
        let server = || ComfyServer::new("studio", "https://gpu.example:8188/comfy");
        let account = "comfyui:gpu.example:8188";
        let (checked, sent) = comfy(account, server(), KEY, 401);
        assert_eq!(checked, Ok(KeyCheck::Verified));
        assert!(sent.iter().all(|request| request.url == "https://gpu.example:8188/comfy/system_stats"), "{sent:?}");
        assert!(sent[0].secret_headers.contains(&"authorization".to_owned()));
        assert_eq!(sent.iter().filter(|request| request.headers.iter().any(|(_, value)| value.contains(KEY))).count(), 1);
        // Refused, and nothing else asked.
        let (checked, sent) = comfy(account, server(), "another", 401);
        let error = checked.unwrap_err();
        assert!(error.kind == ErrorKind::Authentication && error.message.contains("the ComfyUI server"), "{error:?}");
        assert_eq!(sent.len(), 1);
        // A stock ComfyUI takes any token, so accepting one says nothing.
        assert_eq!(comfy(account, server(), KEY, 200).0, Ok(KeyCheck::Unverifiable(COMFY_OPEN)));
        assert_eq!(comfy(account, server(), KEY, 502).0, Ok(KeyCheck::Unverifiable(COMFY_UNSURE)));
        // No server has that address any more.
        let (checked, sent) = comfy("comfyui:old.example:8188", server(), KEY, 401);
        assert_eq!((checked, sent.len()), (Ok(KeyCheck::Unverifiable(COMFY_GONE)), 0));
    }

    #[test]
    fn a_comfyui_token_check_never_sends_it_in_the_clear() {
        use crate::settings::ComfyServer;
        let server = ComfyServer::new("studio", "http://gpu.example:8188");
        let (checked, sent) = comfy("comfyui:gpu.example:8188", server.clone(), KEY, 401);
        assert_eq!((checked, sent.len()), (Ok(KeyCheck::Unverifiable(COMFY_IN_CLEAR)), 0));
        let allowed = ComfyServer { allow_insecure_token: true, ..server };
        assert_eq!(comfy("comfyui:gpu.example:8188", allowed, KEY, 401).0, Ok(KeyCheck::Verified));
        assert_eq!(comfy("comfyui:192.168.1.5:8188", ComfyServer::new("lan", "http://192.168.1.5:8188"), KEY, 401).0, Ok(KeyCheck::Verified));
    }

    /// The settings the app runs with and the file as it is now can differ: the token goes out only
    /// when both let it.
    #[test]
    fn a_comfyui_token_check_needs_every_view_of_the_settings_to_allow_it() {
        use crate::settings::ComfyServer;
        let refused = ComfyServer::new("studio", "http://gpu.example:8188");
        let allowed = ComfyServer { allow_insecure_token: true, ..refused.clone() };
        let secure = ComfyServer::new("studio", "https://gpu.example:8188");
        let check = |views| comfy_views("comfyui:gpu.example:8188", views, KEY, 401);
        for views in [vec![vec![refused.clone()], vec![allowed.clone()]], vec![vec![allowed.clone()], vec![refused.clone()]], vec![vec![secure], vec![refused]]]
        {
            let (checked, sent) = check(views);
            assert_eq!((checked, sent.len()), (Ok(KeyCheck::Unverifiable(COMFY_IN_CLEAR)), 0));
        }
        assert_eq!(check(vec![vec![allowed.clone()], vec![allowed.clone()]]).0, Ok(KeyCheck::Verified));
        assert_eq!(check(vec![vec![allowed], vec![]]).0, Ok(KeyCheck::Verified), "a server only one view has is checked there");
    }

    #[test]
    fn a_rejected_key_is_an_auth_error_that_never_quotes_the_reply() {
        // OpenAI's 401 echoes part of the key; the error must not.
        let echo = format!(r#"{{"error": {{"message": "Incorrect API key provided: {KEY}"}}}}"#);
        for (account, status, body) in
            [("openai", 401, echo.as_str()), ("anthropic", 403, "{}"), ("gemini", 400, r#"{"error":{"details":[{"reason":"API_KEY_INVALID"}]}}"#)]
        {
            let err = run(account, &Fixture::status(status, body)).unwrap_err();
            assert_eq!(err.kind, ErrorKind::Authentication, "{account}");
            assert!(err.message.starts_with("rejected") && !err.message.contains("abcdefghij"), "{}", err.message);
        }
        // A 403 may be a valid key without access, and says so.
        let err = run("anthropic", &Fixture::status(403, "{}")).unwrap_err();
        assert!(err.message.starts_with("rejected or not allowed:"), "{}", err.message);
    }

    #[test]
    fn other_answers_are_errors_that_dont_claim_a_verdict() {
        for (status, body, kind) in [
            (400, "{}", ErrorKind::Network),
            (404, "{}", ErrorKind::Network),
            (429, "{}", ErrorKind::Busy),
            (503, "{}", ErrorKind::Network),
            (302, "", ErrorKind::Network),
            // A captive portal or proxy page is not the provider saying yes.
            (200, "<html>sign in</html>", ErrorKind::Network),
        ] {
            let err = run("openai", &Fixture::status(status, body)).unwrap_err();
            assert_eq!(err.kind, kind, "{status}");
            // Only a server error is worth retrying later.
            assert_eq!(err.message.contains("try again later"), status == 503, "{status}: {}", err.message);
        }
        let fails = |kind, message: &str| Fixture { reply: Err(ProviderError::new(kind, message)), sent: Mutex::new(vec![]) };
        let err = run("openai", &fails(nodecraft_providers::ErrorKind::Timeout, "timed out")).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Timeout);
        let err = run("openai", &fails(nodecraft_providers::ErrorKind::Network, &format!("refused near {KEY}"))).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Network);
        assert!(!err.message.contains("abcdefghij"), "{}", err.message);
    }
}
