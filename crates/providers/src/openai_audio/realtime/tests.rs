//! Synthetic Realtime sessions over a scripted socket: no network, recordings or paid requests.
use super::super::socket::{Socket, Sockets};
use super::*;
use futures::executor::block_on;
use std::collections::VecDeque;
use std::sync::Mutex;

const KEY: &str = "fixture-key-not-real";

/// What the server says: an event, or how the connection fails.
type Script = Vec<Result<Value, ProviderError>>;
/// An address and the headers sent to it.
type Opened = (String, Vec<(String, String)>);
#[derive(Default)]
struct Scripted {
    refuse: Option<ProviderError>,
    script: Mutex<VecDeque<Result<Value, ProviderError>>>,
    sent: Arc<Mutex<Vec<Value>>>,
    opened: Mutex<Vec<Opened>>,
}
struct Line {
    script: VecDeque<Result<Value, ProviderError>>,
    sent: Arc<Mutex<Vec<Value>>>,
}
impl Socket for Line {
    fn send(&mut self, text: String) -> BoxFuture<'_, Result<(), ProviderError>> {
        self.sent.lock().unwrap().push(serde_json::from_str(&text).unwrap());
        Box::pin(async { Ok(()) })
    }
    fn receive(&mut self) -> BoxFuture<'_, Result<String, ProviderError>> {
        let next = self.script.pop_front().unwrap_or_else(|| Err(ProviderError::new(ErrorKind::Network, "The connection to OpenAI was closed")));
        Box::pin(async move { next.map(|event| event.to_string()) })
    }
}
impl Sockets for Scripted {
    fn open(&self, url: String, headers: Vec<(String, String)>) -> BoxFuture<'static, Result<Box<dyn Socket>, ProviderError>> {
        self.opened.lock().unwrap().push((url, headers));
        let line = Line { script: std::mem::take(&mut *self.script.lock().unwrap()), sent: self.sent.clone() };
        let refuse = self.refuse.clone();
        Box::pin(async move {
            match refuse {
                Some(error) => Err(error),
                None => Ok(Box::new(line) as Box<dyn Socket>),
            }
        })
    }
}
/// The adapter's HTTP transport: Realtime speech never uses it.
struct NoHttp;
impl Http for NoHttp {
    fn send(&self, _: crate::HttpRequest) -> BoxFuture<'_, Result<crate::HttpResponse, ProviderError>> {
        panic!("no HTTP request")
    }
}

fn job(text: &str, params: Value) -> ProviderJob {
    ProviderJob {
        model: REALTIME.into(),
        params: params.as_object().unwrap().clone(),
        inputs: vec![JobInput::Text { role: "prompt".into(), text: text.into() }],
        idempotency_key: "nodecraft:r:1".into(),
    }
}
/// The submit's result, the transport it used, and whether it proved that nothing was bought.
fn run(job: &ProviderJob, sockets: Scripted) -> (Result<Completed, ProviderError>, Arc<Scripted>, bool) {
    let sockets = Arc::new(sockets);
    let provider = OpenAiAudio::new(Secret::new(KEY).unwrap(), Arc::new(NoHttp)).with_sockets(sockets.clone());
    let context = SubmitContext::new();
    let result = block_on(provider.submit_with_delivery(job, &context)).map(|submission| match submission {
        Submission::Finished(done) => done,
        _ => panic!("speech is synchronous"),
    });
    (result, sockets, context.finish_error().is_some())
}
fn script(events: Script) -> Scripted {
    Scripted { script: Mutex::new(events.into()), ..Scripted::default() }
}
fn ready() -> Script {
    vec![Ok(json!({"type": "session.created", "session": {}})), Ok(json!({"type": "session.updated", "session": {}}))]
}
fn delta(pcm: &[u8]) -> Result<Value, ProviderError> {
    Ok(json!({"type": "response.output_audio.delta", "response_id": "r", "delta": base64::engine::general_purpose::STANDARD.encode(pcm)}))
}
fn ended(response: Value) -> Result<Value, ProviderError> {
    Ok(json!({"type": "response.done", "response": response}))
}
fn speaking(after: Script) -> Scripted {
    let mut events = ready();
    events.push(Ok(json!({"type": "response.created", "response": {"id": "r", "status": "in_progress"}})));
    events.extend(after);
    script(events)
}
fn usage() -> Value {
    json!({"total_tokens": 340, "input_tokens": 100, "output_tokens": 240,
        "input_token_details": {"text_tokens": 100, "audio_tokens": 0, "cached_tokens": 40, "cached_tokens_details": {"text_tokens": 40, "audio_tokens": 0}},
        "output_token_details": {"text_tokens": 40, "audio_tokens": 200}})
}

#[test]
fn a_session_speaks_the_text_and_is_charged_for_the_tokens_it_reports() {
    let events = vec![
        Ok(json!({"type": "rate_limits.updated"})),
        delta(&[1, 2, 3, 4]),
        // An error that leaves the session running doesn't end the speech.
        Ok(json!({"type": "error", "error": {"type": "invalid_request_error", "code": "unknown", "message": "unrelated"}})),
        delta(&[5, 6]),
        Ok(json!({"type": "response.output_audio.done"})),
        ended(json!({"id": "r", "status": "completed", "usage": usage()})),
    ];
    let (result, sockets, _) = run(&job("Hello, 雪.", json!({"voice": "cedar", "speed": 1.25, "instructions": " Gently. "})), speaking(events));
    let done = result.unwrap();
    let [Output::Bytes { mime, bytes }] = done.outputs.as_slice() else { panic!("one file") };
    assert_eq!((mime.as_str(), nodecraft_media::sniff(bytes).map(|m| m.mime)), ("audio/wav", Some("audio/wav")));
    assert_eq!(bytes.len(), 44 + 6);
    assert_eq!(&bytes[..4], b"RIFF");
    assert_eq!(bytes[4..8], 42u32.to_le_bytes());
    assert_eq!(bytes[24..28], 24_000u32.to_le_bytes());
    assert_eq!(bytes[40..44], 6u32.to_le_bytes());
    assert_eq!(bytes[44..], [1, 2, 3, 4, 5, 6]);
    // 60 text × 0.6 + 40 cached × 0.06 + 40 text out × 2.4 + 200 audio × 20, in millionths.
    assert_eq!(done.usage.cost.unwrap(), Money::new(Currency::USD, 4_135));
    let opened = sockets.opened.lock().unwrap();
    let [(url, headers)] = opened.as_slice() else { panic!("one connection") };
    assert_eq!(url, "wss://api.openai.com/v1/realtime?model=gpt-realtime-2.1-mini");
    assert_eq!(headers.as_slice(), [("Authorization".into(), format!("Bearer {KEY}")), ("User-Agent".into(), crate::USER_AGENT.into())]);
    let sent = sockets.sent.lock().unwrap();
    let [session, response] = sent.as_slice() else { panic!("two events: {sent:?}") };
    assert_eq!(session["type"], "session.update");
    assert_eq!(session["session"]["audio"]["output"], json!({"format": {"type": "audio/pcm", "rate": 24000}, "voice": "cedar", "speed": 1.25}));
    assert!(session["session"]["instructions"].as_str().unwrap().ends_with("How to speak: Gently."), "{session}");
    assert_eq!(
        response,
        &json!({"type": "response.create", "response": {"conversation": "none", "output_modalities": ["audio"], "max_output_tokens": 4096,
            "input": [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Hello, 雪."}]}]}})
    );
}

#[test]
fn a_short_text_is_held_to_fewer_tokens_than_a_long_one() {
    let limit = |bytes: usize| prepare(&job(&"a".repeat(bytes), json!({}))).unwrap().max_tokens;
    assert_eq!((limit(1), limit(SHORT_TEXT_BYTES), limit(SHORT_TEXT_BYTES + 1), limit(4096)), (json!(4096), json!(4096), json!("inf"), json!("inf")));
}

#[test]
fn what_openai_refuses_before_making_anything_is_not_charged() {
    let refusal = |code: &str, kind: &str| Ok(json!({"type": "error", "error": {"type": kind, "code": code, "message": "The voice isn't available"}}));
    let with = |events: Script| {
        let mut all = ready();
        all.extend(events);
        script(all)
    };
    let failed = |code: &str| {
        speaking(vec![ended(
            json!({"status": "failed", "status_details": {"type": "failed", "error": {"code": code, "message": "The voice isn't available"}}, "usage": {"input_tokens": 0, "output_tokens": 0}}),
        )])
    };
    for (what, sockets, kind) in [
        ("connection", Scripted { refuse: Some(ProviderError::new(ErrorKind::Auth, "refused")), ..Scripted::default() }, ErrorKind::Auth),
        ("lost before the session", script(vec![]), ErrorKind::Network),
        ("lost before the request", script(ready().into_iter().take(1).collect()), ErrorKind::Network),
        ("session", script(vec![Ok(json!({"type": "session.created"})), refusal("invalid_value", "invalid_request_error")]), ErrorKind::UnsupportedInput),
        ("unknown session error", script(vec![refusal("", "server_error")]), ErrorKind::Server),
        ("request", with(vec![refusal("invalid_value", "invalid_request_error")]), ErrorKind::UnsupportedInput),
        ("rate", failed("rate_limit_exceeded"), ErrorKind::RateLimited),
        ("quota", failed("insufficient_quota"), ErrorKind::Budget),
    ] {
        let (result, _, free) = run(&job("Hello", json!({})), sockets);
        let error = result.unwrap_err();
        assert_eq!(error.kind, kind, "{what}: {error:?}");
        assert!(free, "{what}");
        assert!(!error.message.contains("billed"), "{what}: {}", error.message);
        if !matches!(kind, ErrorKind::Network | ErrorKind::Auth) {
            assert_eq!(error.message, "OpenAI refused the speech: The voice isn't available", "{what}");
        }
    }
}

#[test]
fn anything_unclear_after_the_request_may_have_been_billed() {
    let lost = || Err(ProviderError::new(ErrorKind::Network, "The connection to OpenAI was lost"));
    let failed =
        |code: &str, usage: Value| ended(json!({"status": "failed", "status_details": {"error": {"code": code, "type": "server_error"}}, "usage": usage}));
    let mut unanswered = ready();
    unanswered.push(lost());
    let mut unknown = ready();
    unknown.push(Ok(json!({"type": "error", "error": {"type": "server_error", "message": "try later"}})));
    for (what, sockets, kind) in [
        ("lost request", script(unanswered), ErrorKind::Network),
        ("unknown refusal", script(unknown), ErrorKind::Server),
        ("lost before any sound", speaking(vec![lost()]), ErrorKind::Network),
        ("rate limit with usage", speaking(vec![failed("rate_limit_exceeded", usage())]), ErrorKind::RateLimited),
        ("server failure", speaking(vec![failed("server_error", Value::Null)]), ErrorKind::Server),
        ("cut off", speaking(vec![ended(json!({"status": "incomplete", "status_details": {"reason": "max_output_tokens"}}))]), ErrorKind::JobFailed),
        // Sound the filter stopped is not handed on.
        (
            "filtered",
            speaking(vec![delta(&[1, 2]), ended(json!({"status": "incomplete", "status_details": {"reason": "content_filter"}}))]),
            ErrorKind::BlockedContent,
        ),
        ("cancelled", speaking(vec![ended(json!({"status": "cancelled"}))]), ErrorKind::JobFailed),
        ("silence", speaking(vec![ended(json!({"status": "completed"}))]), ErrorKind::Malformed),
        ("half a sample", speaking(vec![delta(&[1]), ended(json!({"status": "completed"}))]), ErrorKind::Malformed),
        ("no result", speaking(vec![Ok(json!({"type": "response.done"}))]), ErrorKind::Malformed),
        ("bad audio", speaking(vec![Ok(json!({"type": "response.output_audio.delta", "delta": "%%"}))]), ErrorKind::Malformed),
        ("audio of the wrong type", speaking(vec![Ok(json!({"type": "response.output_audio.delta", "delta": 7}))]), ErrorKind::Malformed),
    ] {
        let (result, _, free) = run(&job("Hello", json!({})), sockets);
        let error = result.unwrap_err();
        assert_eq!(error.kind, kind, "{what}: {error:?}");
        assert!(!free, "{what}");
        assert!(error.message.ends_with("; it may have been billed"), "{what}: {}", error.message);
    }
}

#[test]
fn sound_already_paid_for_is_kept_when_the_speech_ends_early() {
    let failure = |kind: ErrorKind, message: &str| Err(ProviderError::new(kind, message));
    let failed = json!({"status": "failed", "status_details": {"error": {"code": "rate_limit_exceeded"}}});
    let limit = json!({"status": "incomplete", "status_details": {"reason": "max_output_tokens"}, "usage": usage()});
    let reported = Some(Money::new(Currency::USD, 4_135));
    for (what, end, why, cost) in [
        ("token limit", ended(limit), "OpenAI reached the most it speaks in one go; split the text into shorter ones", reported),
        ("cancelled", ended(json!({"status": "cancelled", "usage": usage()})), "OpenAI stopped the speech", reported),
        ("failed", ended(failed), "OpenAI refused the speech", None),
        ("lost", failure(ErrorKind::Network, "The connection to OpenAI was lost"), "The connection to OpenAI was lost", None),
        (
            "too slow",
            failure(ErrorKind::Timeout, "The connection to OpenAI took longer than an hour"),
            "The connection to OpenAI took longer than an hour",
            None,
        ),
        ("no result", Ok(json!({"type": "response.done"})), "OpenAI ended the speech without a result", None),
        ("bad audio", Ok(json!({"type": "response.output_audio.delta", "delta": "%%"})), "OpenAI sent speech that can't be read", None),
    ] {
        // The last sample is only half there.
        let (result, _, free) = run(&job("Hello", json!({})), speaking(vec![delta(&[1, 2, 3, 4]), delta(&[5]), end]));
        let done = result.unwrap_or_else(|error| panic!("{what}: {error:?}"));
        let [Output::Bytes { mime, bytes }] = done.outputs.as_slice() else { panic!("{what}: one file") };
        assert_eq!((mime.as_str(), &bytes[40..44], &bytes[44..]), ("audio/wav", &4u32.to_le_bytes()[..], &[1, 2, 3, 4][..]), "{what}");
        assert_eq!(done.cut_short, Some(format!("the speech stops before the text ends: {why}")), "{what}");
        assert_eq!(done.usage.cost, cost, "{what}: what OpenAI reports, or else the quoted most");
        assert!(!free, "{what}");
    }
}

/// Text events ready to send, built once each: an hour of sound is too long to render every time.
struct Long {
    events: VecDeque<Arc<str>>,
}
impl Socket for Long {
    fn send(&mut self, _: String) -> BoxFuture<'_, Result<(), ProviderError>> {
        Box::pin(async { Ok(()) })
    }
    fn receive(&mut self) -> BoxFuture<'_, Result<String, ProviderError>> {
        let next = self.events.pop_front().unwrap();
        Box::pin(async move { Ok(next.to_string()) })
    }
}
struct LongServer(Mutex<Option<Long>>);
impl Sockets for LongServer {
    fn open(&self, _: String, _: Vec<(String, String)>) -> BoxFuture<'static, Result<Box<dyn Socket>, ProviderError>> {
        let line = self.0.lock().unwrap().take().unwrap();
        Box::pin(async move { Ok(Box::new(line) as Box<dyn Socket>) })
    }
}

#[test]
fn the_longest_text_at_the_slowest_speed_is_kept_whole() {
    // 4,096 Chinese characters take about 14 minutes to read aloud, and four times that at 0.25.
    let seconds = 14 * 60 * 4;
    let chunk = 120;
    let sound = delta(&vec![7u8; chunk * BYTES_PER_SECOND as usize]).unwrap().to_string();
    let sound: Arc<str> = sound.into();
    let mut events: VecDeque<Arc<str>> = ready().into_iter().map(|event| event.unwrap().to_string().into()).collect();
    events.extend(std::iter::repeat_n(sound, seconds / chunk));
    events.push_back(ended(json!({"status": "completed", "usage": usage()})).unwrap().to_string().into());
    let provider = OpenAiAudio::new(Secret::new(KEY).unwrap(), Arc::new(NoHttp)).with_sockets(Arc::new(LongServer(Mutex::new(Some(Long { events })))));
    let text = "雪".repeat(4096);
    let Submission::Finished(done) = block_on(provider.submit(&job(&text, json!({"speed": 0.25})))).unwrap() else { panic!("speech is synchronous") };
    let [Output::Bytes { bytes, .. }] = done.outputs.as_slice() else { panic!("one file") };
    assert_eq!((bytes.len(), done.cut_short), (WAV_HEADER_BYTES + seconds * BYTES_PER_SECOND as usize, None));
}

#[test]
fn a_file_has_room_for_all_a_request_can_make() {
    let short = Some(SHORT_TEXT_BYTES);
    // 4,096 and 32,000 tokens at 20 a second, 48,000 bytes a second.
    assert_eq!(largest_file_bytes(short, 1.0), 9_830_400 + 44);
    assert_eq!(largest_file_bytes(short, 0.25), 39_321_600 + 44);
    assert_eq!(largest_file_bytes(Some(SHORT_TEXT_BYTES + 1), 1.0), 76_800_000 + 44);
    assert_eq!(largest_file_bytes(None, 1.0), largest_file_bytes(Some(4096), 1.0));
    // Below this speed, only the very longest readings reach the cap, and what fits is kept.
    assert!(largest_file_bytes(None, 0.3) < MAX_FILE_BYTES as u64);
    for speed in [0.25, 0.0, -1.0, f64::NAN] {
        assert_eq!(largest_file_bytes(None, speed), MAX_FILE_BYTES as u64, "{speed}");
    }
}

#[test]
fn a_reading_past_the_largest_file_keeps_what_fits() {
    let mut speech = Recording::new(WAV_HEADER_BYTES + 6);
    speech.add(&[1, 2, 3, 4]).unwrap();
    let error = speech.add(&[5, 6, 7, 8]).unwrap_err();
    let done = speech.cut_short(error, None).unwrap();
    let [Output::Bytes { bytes, .. }] = done.outputs.as_slice() else { panic!("one file") };
    assert_eq!(bytes[44..], [1, 2, 3, 4, 5, 6]);
    assert_eq!(done.cut_short.unwrap(), "the speech stops before the text ends: OpenAI's speech is longer than NodeCraft keeps; shorten the text");
}

#[test]
fn the_key_is_never_repeated() {
    let mut events = ready();
    events.push(Ok(json!({"type": "error", "error": {"type": "invalid_request_error", "message": format!("Bad key {KEY}")}})));
    let (result, _, _) = run(&job("Hello", json!({})), script(events));
    let error = result.unwrap_err();
    assert!(!error.message.contains(KEY), "{}", error.message);
}

#[test]
fn settings_the_model_lacks_are_refused_before_connecting() {
    for (text, params) in [
        ("Hello", json!({"voice": "nova"})),
        ("Hello", json!({"voice": 3})),
        ("Hello", json!({"speed": 1.6})),
        ("Hello", json!({"speed": 0.2})),
        ("Hello", json!({"instructions": "a".repeat(4097)})),
        ("Hello", json!({"format": "mp3"})),
        ("  ", json!({})),
        ("a".repeat(4097).as_str(), json!({})),
    ] {
        let (result, sockets, free) = run(&job(text, params.clone()), Scripted::default());
        assert_eq!(result.unwrap_err().kind, ErrorKind::UnsupportedInput, "{params}");
        assert!(sockets.opened.lock().unwrap().is_empty());
        assert!(free);
    }
}

#[test]
fn usage_that_does_not_add_up_has_no_cost() {
    for bad in [
        json!({}),
        json!({"input_tokens": 1}),
        json!({"input_tokens": -1, "output_tokens": 1}),
        json!({"input_tokens": 1, "output_tokens": u64::MAX}),
        json!({"input_tokens": 1, "output_tokens": 1, "output_token_details": {"text_tokens": 2}}),
        json!({"input_tokens": 1, "output_tokens": 1, "input_token_details": {"audio_tokens": 1, "cached_tokens_details": {"audio_tokens": 2}}}),
        json!({"input_tokens": 1, "output_tokens": 1, "input_token_details": {"audio_tokens": "1"}}),
    ] {
        assert_eq!(cost(&bad), None, "{bad}");
    }
    // Tokens the details don't break down count at the dearer price.
    assert_eq!(cost(&json!({"input_tokens": 10, "output_tokens": 10})), Some(Money::new(Currency::USD, 206)));
}

#[test]
fn the_catalogs_most_a_reading_can_cost_covers_what_the_request_allows() {
    use nodecraft_catalog::{Catalog, Pricing};
    let catalog = Catalog::builtin().unwrap();
    let model = catalog.get("openai-audio.realtime-mini").unwrap();
    assert_eq!(model.provider_model, REALTIME);
    let Pricing::ByTextLength { short_bytes, short, long } = &model.pricing else { panic!("{:?}", model.pricing) };
    assert_eq!(usize::try_from(*short_bytes).unwrap(), SHORT_TEXT_BYTES);
    // A token is at least one byte, so the bytes sent bound the input; every output token is
    // priced as audio, the dearest. The model's own limit is 32,000 output tokens.
    let most = |text: usize, output: u64| {
        let fixed = prepare(&job("a", json!({}))).unwrap().instructions.len() + " How to speak: ".len();
        let input = u64::try_from(text + 4 * 4096 + fixed).unwrap();
        cost(&json!({"input_tokens": input, "output_tokens": output})).unwrap()
    };
    assert!(most(SHORT_TEXT_BYTES, u64::from(MAX_TOKENS)).micros <= short.0.micros);
    assert!(most(4 * 4096, 32_000).micros <= long.0.micros);
}

/// The key belongs to the server at the custom address (#1271): it never goes to OpenAI.
#[test]
fn a_custom_address_is_where_the_connection_goes() {
    for (base, opened) in
        [("https://gateway.example/there", Some("wss://gateway.example/there/realtime?model=gpt-realtime-2.1-mini")), ("http://127.0.0.1:9/v1", None)]
    {
        let sockets = Arc::new(Scripted::default());
        let provider =
            OpenAiAudio::new(Secret::new(KEY).unwrap(), Arc::new(NoHttp)).with_sockets(sockets.clone()).at(&crate::base_url::BaseUrl::parse(base).unwrap());
        assert!(block_on(provider.submit(&job("A pier", json!({})))).is_err(), "the script says nothing");
        let asked: Vec<String> = sockets.opened.lock().unwrap().iter().map(|(url, _)| url.clone()).collect();
        assert_eq!(asked, Vec::from_iter(opened.map(str::to_owned)), "{base}");
    }
}
