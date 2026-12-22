use super::*;

fn png(pixel: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
    let image = image::RgbImage::from_fn(200, 100, |x, y| image::Rgb(pixel(x, y)));
    let mut bytes = std::io::Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    bytes.into_inner()
}

#[test]
fn one_colour_or_a_few_specks_is_blank_and_a_drawn_page_is_not() {
    let blank = |png: Vec<u8>| Picture::read(&png).unwrap().blank();
    assert!(blank(png(|_, _| [8, 8, 9])));
    // Many colours, but in a hundredth of a hundredth of the page.
    assert!(blank(png(|x, y| if y == 0 && x < 40 { [x as u8, 0, 0] } else { [8, 8, 9] })));
    // Half of it drawn, but as one flat block: the background and no content.
    assert!(blank(png(|x, _| if x < 100 { [40, 40, 40] } else { [8, 8, 9] })));
    assert!(!blank(png(|x, y| if y < 10 { [x as u8, 60, 60] } else { [8, 8, 9] })));
    assert!(Picture::read(b"not a picture").is_err());
}

#[test]
fn only_files_of_the_site_are_served() {
    let dir = Path::new("/site");
    assert_eq!(site::file("GET /nodecraft/ HTTP/1.1", dir), Some(dir.join("index.html")));
    assert_eq!(site::file("GET /nodecraft/a/b.wasm?v=1 HTTP/1.1", dir), Some(dir.join("a/b.wasm")));
    for refused in ["GET /a.js HTTP/1.1", "GET /nodecraft/../secret HTTP/1.1", "GET /nodecraft//etc/passwd HTTP/1.1", "POST /nodecraft/ HTTP/1.1", "GET", ""] {
        assert_eq!(site::file(refused, dir), None, "{refused}");
    }
}

#[test]
fn arguments_are_a_site_and_a_folder_for_pictures() {
    assert_eq!(arguments(&[]), Ok((None, None)));
    assert_eq!(arguments(&["--shots", "out", "site"]), Ok((Some("site".into()), Some("out".into()))));
    for bad in [&["--shots"][..], &["a", "b"], &["--wat"]] {
        assert!(arguments(bad).is_err(), "{bad:?}");
    }
}

/// A page standing in for the app: `status` as its status line, `body` as the rest.
fn try_page(chrome: &mut Chrome, status: &str, body: &str) -> Result<Picture, String> {
    let dir = tempfile::tempdir().unwrap();
    let page = format!(
        "<!doctype html><meta charset=\"utf-8\"><title>x</title><link rel=\"icon\" href=\"data:,\"><style>body {{ margin: 0; background: #080809 }}</style>{body}{status}"
    );
    std::fs::write(dir.path().join("index.html"), page).unwrap();
    let site = Site::serve(dir.path()).unwrap();
    let limits = Limits { start: Duration::from_secs(3), step: Duration::from_secs(2), settle: Duration::from_millis(300) };
    let page = chrome.open().unwrap();
    boot(chrome, &page, &site.url, limits)
}

/// What the check exists for: each way the app can fail to start is a failure here.
#[test]
#[ignore = "needs Chrome; nightly.yml runs it before the real app"]
fn a_page_that_stopped_drew_nothing_or_reported_an_error_fails() {
    const DRAWN: &str = r#"<div style="height: 200px; background: linear-gradient(90deg, #f00, #00f)"></div>"#;
    const READY: &str = r#"<p id="nodecraft_status"></p>"#;
    let mut chrome = Chrome::launch().unwrap();

    let drawn = try_page(&mut chrome, READY, DRAWN).unwrap();
    assert!(!drawn.blank(), "{drawn}");

    let error = |result: Result<Picture, String>| result.unwrap_err();
    let blank = error(try_page(&mut chrome, READY, "<canvas></canvas>"));
    assert!(blank.contains("the page is blank"), "{blank}");
    let loading = error(try_page(&mut chrome, r#"<p id="nodecraft_status">Loading NodeCraft…</p>"#, DRAWN));
    assert!(loading.contains("still says \"Loading NodeCraft…\""), "{loading}");
    let stopped = error(try_page(&mut chrome, r#"<p id="nodecraft_status" class="stopped">Reload the page</p>"#, DRAWN));
    assert!(stopped.contains("the app stopped: Reload the page"), "{stopped}");
    let missing = error(try_page(&mut chrome, READY, &format!(r#"{DRAWN}<img src="gone.png">"#)));
    assert!(missing.contains("404") && missing.contains("gone.png"), "{missing}");
    let console = error(try_page(&mut chrome, READY, &format!("{DRAWN}<script>console.error('panicked at')</script>")));
    assert!(console.contains("panicked at"), "{console}");
    let thrown = error(try_page(&mut chrome, READY, &format!("{DRAWN}<script>null.x</script>")));
    assert!(thrown.contains("TypeError"), "{thrown}");
    // It draws and then goes: what a panic a few frames in looks like.
    let late = error(try_page(&mut chrome, READY, &format!("{DRAWN}<script>addEventListener('mousemove', () => {{ throw Error('later') }})</script>")));
    assert!(late.contains("later"), "{late}");
    let other = error(try_page(&mut chrome, "", DRAWN));
    assert!(other.contains("is this the browser app?"), "{other}");
}
