use super::*;
use std::sync::Mutex;

#[derive(Default)]
struct Wire(Mutex<Vec<(String, bool)>>);
impl Http for Wire {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        self.0.lock().unwrap().push((request.url, true));
        Box::pin(async { Ok(HttpResponse { status: 200, headers: vec![], body: b"ok".to_vec() }) })
    }
    fn send_no_redirect(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        self.0.lock().unwrap().push((request.url, false));
        Box::pin(async { Ok(HttpResponse { status: 200, headers: vec![], body: b"ok".to_vec() }) })
    }
}

#[test]
fn only_what_is_below_a_base_is_moved() {
    let base = "https://api.example.com/v1";
    for (url, rest) in [
        ("https://api.example.com/v1", Some("")),
        ("https://api.example.com/v1/jobs?x=1", Some("/jobs?x=1")),
        ("https://api.example.com/v1?x=1", Some("?x=1")),
        ("https://api.example.com/v10/jobs", None),
        ("https://api.example.com.evil.example/v1/jobs", None),
        ("http://api.example.com/v1/jobs", None),
    ] {
        assert_eq!(below(url, base), rest, "{url}");
    }
    for (url, rest) in [
        ("https://api.eu1.bfl.ai/v1/get_result?id=1", Some("/get_result?id=1")),
        ("https://api..bfl.ai/v1/x", None),
        ("https://api.a.b.bfl.ai/v1/x", None),
        ("https://api.x/.bfl.ai/v1/x", None),
        ("https://api.x@evil.bfl.ai/v1/x", None),
    ] {
        assert_eq!(below(url, "https://api.*.bfl.ai/v1"), rest, "{url}");
    }
}

#[test]
fn a_key_goes_to_the_set_address_or_nowhere() {
    let wire = Arc::new(Wire::default());
    let http = MovedHttp::new(wire.clone(), &["https://api.example.com/v1"], BaseUrl::parse("http://127.0.0.1:9/v2").unwrap());
    let keyed = |url: &str| HttpRequest::get(url).secret_header("Authorization", "Bearer fixture");
    use futures::executor::block_on;
    block_on(http.send_no_redirect(keyed("https://api.example.com/v1/jobs"))).unwrap();
    block_on(http.send(keyed("https://api.example.com/v1/jobs"))).unwrap();
    block_on(http.send(HttpRequest::get("https://cdn.example.com/a.png"))).unwrap();
    let moved = "http://127.0.0.1:9/v2/jobs".to_owned();
    let expected = vec![(moved.clone(), false), (moved, false), ("https://cdn.example.com/a.png".to_owned(), true)];
    assert_eq!(*wire.0.lock().unwrap(), expected, "a request with a key follows no redirect");
    let mut sink = |_: &[u8]| Ok(());
    let context = RequestContext::fixture();
    let away = || keyed("https://elsewhere.example/v1/jobs");
    let refusals = [
        block_on(http.send(away())).unwrap_err(),
        block_on(http.send_no_redirect(away())).unwrap_err(),
        block_on(http.send_streaming(away(), &mut sink)).unwrap_err(),
        block_on(http.send_streaming_no_redirect(away(), &mut sink)).unwrap_err(),
        block_on(http.send_streaming_no_redirect_bodiless_errors(away(), &mut sink)).unwrap_err(),
        block_on(http.send_with_delivery(away(), &context)).unwrap_err().into_error(),
        block_on(http.send_streaming_with_delivery(away(), &mut sink, &context)).unwrap_err().into_error(),
    ];
    for error in refusals {
        assert!(error.kind == ErrorKind::UnsupportedInput && !error.message.contains("elsewhere"), "{error:?}");
    }
    assert_eq!(wire.0.lock().unwrap().len(), 3, "nothing was sent for a refused request");
}

/// A gateway that passes Google's redirect to a finished video on: the key stays at the gateway.
#[test]
fn a_file_is_followed_to_another_origin_without_the_key() {
    struct Redirecting(&'static str, Mutex<Vec<(String, bool)>>);
    impl Http for Redirecting {
        fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
            self.1.lock().unwrap().push((request.url.clone(), request.has_secret()));
            Box::pin(async { Ok(HttpResponse { status: 200, headers: vec![], body: b"video".to_vec() }) })
        }
        fn send_no_redirect(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
            self.1.lock().unwrap().push((request.url.clone(), request.has_secret()));
            let to = vec![("location".to_owned(), self.0.to_owned())];
            Box::pin(async { Ok(HttpResponse { status: 302, headers: to, body: vec![] }) })
        }
    }
    let ask = |location: &'static str, method: HttpMethod| {
        let wire = Arc::new(Redirecting(location, Mutex::default()));
        let http = MovedHttp::new(wire.clone(), &["https://api.example.com/v1"], BaseUrl::parse("https://gateway.example/v1").unwrap());
        let request = HttpRequest { method, ..HttpRequest::get("https://api.example.com/v1/file").secret_header("x-goog-api-key", "fixture") };
        let status = futures::executor::block_on(http.send(request)).unwrap().status;
        let sent = std::mem::take(&mut *wire.1.lock().unwrap());
        assert_eq!(sent.first(), Some(&("https://gateway.example/v1/file".to_owned(), true)));
        (status, sent.get(1).cloned())
    };
    assert_eq!(ask("https://storage.example/v.mp4?sig=1", HttpMethod::Get), (200, Some(("https://storage.example/v.mp4?sig=1".into(), false))));
    for location in ["/v1/other", "http://storage.example/v.mp4", "https://127.0.0.1/v.mp4", "file:///etc/passwd"] {
        assert_eq!(ask(location, HttpMethod::Get), (302, None), "{location}");
    }
    assert_eq!(ask("https://storage.example/v.mp4", HttpMethod::Post), (302, None), "what may have been bought isn't asked for elsewhere");
}

#[test]
fn a_chat_request_with_a_key_follows_no_redirect_either() {
    let http = MovedHttp::new(Arc::new(Wire::default()), &["https://api.example.com/v1"], BaseUrl::parse("https://gateway.example/v1").unwrap());
    let keyed = HttpRequest::get("https://api.example.com/v1/chat").secret_header("Authorization", "Bearer fixture");
    assert!(!http.moved(keyed).unwrap().follow_redirects);
    assert!(http.moved(HttpRequest::get("https://cdn.example/a.png")).unwrap().follow_redirects);
}
