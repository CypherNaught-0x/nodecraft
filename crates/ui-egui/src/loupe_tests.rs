use super::*;
use nodecraft_format::AssetStore;
use nodecraft_types::{AssetRef, Blake3, ColorProfile, MediaMeta};
use std::time::{Duration, Instant};

/// A picture whose every pixel tells where it is.
fn png(w: u32, h: u32, color: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    let rgba: Vec<u8> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| color(x, y)).collect();
    nodecraft_media::encode_png(w, h, &rgba, &Limits::default()).unwrap()
}

fn place(x: u32, y: u32) -> [u8; 4] {
    [(x % 251) as u8, (y % 241) as u8, ((x / 251) * 16 + y / 241) as u8, 255]
}

/// All that matters for where its pieces are.
fn plain(frame: [u32; 2]) -> Look {
    Look { first: Blake3::from_bytes([0; 32]).into(), second: None, frame, drawn: false }
}

fn asset(picture: impl Into<Picture>) -> AssetRef {
    let Picture { hash, converts_colors } = picture.into();
    let meta = MediaMeta { color_profile: converts_colors.then_some(ColorProfile::DisplayP3), ..Default::default() };
    AssetRef { hash, mime: "image/png".parse().unwrap(), meta }
}

fn made(store: &AssetStore, look: Look, part: Part) -> (Vec<Color32>, Option<u8>) {
    let sources = std::iter::once(look.first).chain(look.second.map(|(hash, _)| hash)).map(|hash| store.preview_read(&asset(hash)).unwrap()).collect();
    let made = Maker::default().make(&Job { want: Want::Piece(look, part), sources, cancel: Default::default() }).ok().unwrap();
    let image = made.image.unwrap();
    assert_eq!(image.size, part.out.map(|side| side as usize));
    (image.pixels, made.most)
}

fn all(w: f32, h: f32) -> Rect {
    Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h))
}

/// Runs frames until what is asked for has come.
fn shown(loupe: &mut Loupe, ctx: &egui::Context, store: &AssetStore, look: Look, sight: Rect, density: f32) -> Shown {
    let until = Instant::now() + Duration::from_secs(60);
    let mut quiet = 0;
    loop {
        loupe.begin(ctx);
        let shown = loupe.show(ctx, look, sight, density, |hash| store.preview_read(&asset(hash)));
        loupe.end();
        assert!(loupe.texture_bytes() <= MAX_TEXTURE_BYTES);
        quiet = if loupe.settled() { quiet + 1 } else { 0 };
        if quiet > 1 {
            return shown;
        }
        assert!(Instant::now() < until, "the picture came");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn at_its_own_size_a_part_has_the_pictures_own_pixels() {
    let mut store = AssetStore::default();
    let hash = store.insert(&png(2600, 300, place)).unwrap();
    let frame = [2600, 300];
    let (whole, sight) = (whole(plain(frame), 8192), Rect::from_min_size(Pos2::new(1500.0, 40.0), Vec2::new(400.0, 200.0)));
    assert_eq!(whole.out, [2048, 236]);
    assert_eq!(part(frame, whole, all(2600.0, 300.0), 0.5, 8192), None, "all of it is sharp enough when it is small");
    let wanted = part(frame, whole, sight, 1.0, 8192).unwrap();
    assert!(wanted.out == wanted.size && wanted.rect().contains_rect(sight));
    let (pixels, most) = made(&store, Look { first: hash.into(), second: None, frame, drawn: false }, wanted);
    assert_eq!(most, None);
    for (n, pixel) in pixels.iter().enumerate() {
        let n = n as u32;
        let [r, g, b, _] = place(wanted.from[0] + n % wanted.out[0], wanted.from[1] + n / wanted.out[0]);
        assert_eq!(*pixel, Color32::from_rgb(r, g, b), "pixel {n}");
    }
    // Zoomed in further there is nothing more to show; panning within what is there asks for nothing.
    assert_eq!(part(frame, whole, sight, 6.0, 8192), Some(wanted));
    let near = sight.translate(Vec2::new(30.0, 10.0));
    assert!(serves(wanted, part(frame, whole, near, 1.0, 8192).unwrap(), near));
    let far = sight.translate(Vec2::new(700.0, 0.0));
    assert!(!serves(wanted, part(frame, whole, far, 1.0, 8192).unwrap(), far));
}

#[test]
fn a_drawing_is_sharp_at_any_size() {
    let mut store = AssetStore::default();
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="10" height="10" fill="#ff0000"/><rect x="10" width="10" height="10" fill="#0000ff"/></svg>"##;
    let hash = store.insert(svg).unwrap();
    let look = Look { first: hash.into(), second: None, frame: [20, 10], drawn: true };
    let all = whole(look, 8192);
    assert_eq!(all.out, [2048, 1024]);
    let source = AssetRef { mime: nodecraft_media::svg::MIME.parse().unwrap(), ..asset(hash) };
    let job = Job { want: Want::Piece(look, all), sources: vec![store.preview_read(&source).unwrap()], cancel: Default::default() };
    let made = Maker::default().make(&job).ok().unwrap();
    assert_eq!(made.sizes, [(hash.into(), [20, 10])], "its own size, not that of the pixels made of it");
    let pixels = made.image.unwrap().pixels;
    assert_eq!([pixels[1000], pixels[1050]], [Color32::RED, Color32::BLUE], "the edge between them is two pixels wide at most");
}

#[test]
fn no_size_place_or_zoom_asks_for_more_than_a_texture_may_have() {
    let sides = [1, 2, 63, 64, 65, 1000, 2048, 2049, 16_384, MAX_SIDE];
    let numbers = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0, 0.0, 0.001, 0.4, 1.0, 16.0, 1e30];
    for (w, h) in sides.iter().flat_map(|w| sides.iter().map(move |h| (*w, *h))) {
        for limit in [1, 256, 2048, 16_384] {
            let whole = whole(plain([w, h]), limit);
            assert!(whole.out.iter().all(|side| (1..=WHOLE_EDGE.min(limit)).contains(side)));
            for density in numbers {
                for (from, size) in numbers.iter().flat_map(|from| numbers.iter().map(move |size| (*from, *size))) {
                    let sight = Rect::from_min_size(Pos2::new(from, from), Vec2::splat(size));
                    let Some(part) = part([w, h], whole, sight, density, limit) else { continue };
                    assert!(part.out.iter().all(|side| (1..=PART_EDGE.min(limit)).contains(side)), "{part:?}");
                    assert!(u64::from(part.out[0]) * u64::from(part.out[1]) <= PART_PIXELS);
                    assert!(part.from[0] + part.size[0] <= w && part.from[1] + part.size[1] <= h);
                }
            }
        }
    }
}

#[test]
fn the_difference_shows_where_two_pictures_differ() {
    let mut store = AssetStore::default();
    let even = store.insert(&png(40, 20, |_, _| [100, 100, 100, 255])).unwrap();
    let changed = store.insert(&png(40, 20, |x, y| if (10..14).contains(&x) && y == 5 { [103, 100, 90, 255] } else { [100, 100, 100, 255] })).unwrap();
    let frame = [40, 20];
    let at = |gain| made(&store, Look { first: even.into(), second: Some((changed.into(), gain)), frame, drawn: false }, whole(plain(frame), 2048));
    let (pixels, most) = at(1);
    assert_eq!(most, Some(10));
    for (n, pixel) in pixels.iter().enumerate() {
        let differs = (10..14).contains(&(n % 40)) && n / 40 == 5;
        assert_eq!(*pixel, if differs { Color32::from_rgb(3, 0, 10) } else { Color32::BLACK }, "{n}");
    }
    let (brighter, most) = at(8);
    assert_eq!((brighter[5 * 40 + 10], most), (Color32::from_rgb(24, 0, 80), Some(10)), "brighter, but the number stays true");
    assert_eq!(made(&store, Look { first: even.into(), second: Some((even.into(), 8)), frame, drawn: false }, whole(plain(frame), 2048)).1, Some(0));
    // Seen through in one and not in the other is a difference even where both are black.
    let black = store.insert(&png(4, 4, |_, _| [0, 0, 0, 255])).unwrap();
    let clear = store.insert(&png(4, 4, |_, _| [0, 0, 0, 0])).unwrap();
    let (pixels, most) = made(&store, Look { first: black.into(), second: Some((clear.into(), 1)), frame: [4, 4], drawn: false }, whole(plain([4, 4]), 2048));
    assert_eq!((pixels[0], most), (Color32::WHITE, Some(255)));
}

#[test]
fn pictures_of_other_sizes_and_shapes_are_fitted_onto_each_other() {
    let mut store = AssetStore::default();
    let grey = |_, _| [80, 80, 80, 255];
    let (large, small) = (store.insert(&png(64, 64, grey)).unwrap(), store.insert(&png(16, 16, grey)).unwrap());
    let look = |second: Blake3| Look { first: large.into(), second: Some((second.into(), 1)), frame: [64, 64], drawn: false };
    let (pixels, most) = made(&store, look(small), whole(plain([64, 64]), 2048));
    assert_eq!((most, pixels.iter().all(|pixel| *pixel == Color32::BLACK)), (Some(0), true), "the same at another size");
    // A wide one has nothing above and below: that isn't a difference, and shows as nothing.
    let wide = store.insert(&png(64, 32, grey)).unwrap();
    assert_eq!(placed([64, 32], [64, 64]), Rect::from_min_size(Pos2::new(0.0, 16.0), Vec2::new(64.0, 32.0)));
    let (pixels, most) = made(&store, look(wide), whole(plain([64, 64]), 2048));
    assert_eq!(most, Some(0));
    let rows: Vec<_> = pixels.chunks(64).map(|row| row[7]).collect();
    assert!(rows[..16].iter().chain(&rows[48..]).all(|pixel| *pixel == Color32::TRANSPARENT));
    assert!(rows[16..48].iter().all(|pixel| *pixel == Color32::BLACK));
}

#[test]
fn a_huge_picture_stays_within_the_memory_it_may_take() {
    let mut store = AssetStore::default();
    let row = |n: u32| (0..4800u32).flat_map(move |x| [(x / 19) as u8, (n * 2) as u8, 90, 255]).collect::<Vec<u8>>();
    let rgba: Vec<u8> = (0..125).flat_map(|n| row(n).repeat(32)).collect();
    let hash = store.insert(&nodecraft_media::encode_png(4800, 4000, &rgba, &Limits::default()).unwrap()).unwrap();
    let (ctx, mut loupe) = (egui::Context::default(), Loupe::default());
    let look = Look { first: hash.into(), second: None, frame: [4800, 4000], drawn: false };
    let fitted = shown(&mut loupe, &ctx, &store, look, all(4800.0, 4000.0), 0.2);
    assert!(matches!(fitted.whole, Ok(Some(_))) && fitted.part.is_none(), "{fitted:?}");
    assert_eq!(loupe.texture_bytes(), 2048 * 1707 * 4);
    let sight = Rect::from_min_size(Pos2::new(3000.0, 2000.0), Vec2::new(1100.0, 700.0));
    let close = shown(&mut loupe, &ctx, &store, look, sight, 1.0);
    let (texture, place) = close.part.unwrap();
    assert!(place.contains_rect(sight));
    assert_eq!(close.whole, fitted.whole, "the whole one stays behind it");
    // Moving on within the part keeps it, and back at the fitted size it is let go of.
    let moved = shown(&mut loupe, &ctx, &store, look, sight.translate(Vec2::new(50.0, 20.0)), 1.0);
    assert_eq!(moved.part.unwrap().0, texture);
    assert_eq!(shown(&mut loupe, &ctx, &store, look, all(4800.0, 4000.0), 0.2).part, None);
    // On a graphics card that allows less, everything is smaller.
    let mut input = egui::RawInput { max_texture_side: Some(1024), ..Default::default() };
    input.time = Some(1.0);
    ctx.run_ui(input, |_| ()).textures_delta.clear();
    let mut loupe = Loupe::default();
    shown(&mut loupe, &ctx, &store, look, sight, 1.0);
    let textures = loupe.looks[0].whole.iter().chain(&loupe.looks[0].part);
    assert!(textures.flat_map(|texture| texture.handle.size()).all(|side| side <= 1024));
    loupe.close();
    assert_eq!(loupe.texture_bytes(), 0);
}

/// One pixel that is a little different: too faint in a large picture as a whole, and found up close.
#[test]
fn a_faint_difference_in_a_large_picture_is_found_up_close() {
    let mut store = AssetStore::default();
    let [first, second] = [40, 50].map(|red| store.insert(&png(4096, 64, |x, y| [if (x, y) == (3000, 30) { red } else { 40 }, 40, 40, 255])).unwrap());
    let look = Look { first: first.into(), second: Some((second.into(), 1)), frame: [4096, 64], drawn: false };
    let (ctx, mut loupe) = (egui::Context::default(), Loupe::default());
    let far = shown(&mut loupe, &ctx, &store, look, all(4096.0, 64.0), 0.3);
    assert!(far.most.unwrap() < 5, "{far:?}");
    let near = shown(&mut loupe, &ctx, &store, look, Rect::from_min_size(Pos2::new(2800.0, 0.0), Vec2::new(400.0, 64.0)), 1.0);
    assert_eq!(near.most, Some(10));
}

#[test]
fn a_third_picture_takes_the_place_of_one_that_is_gone_and_missing_data_is_asked_for_again() {
    let mut store = AssetStore::default();
    let hashes: Vec<_> = (0..3).map(|n| store.insert(&png(8, 8, |_, _| [n * 60, 0, 0, 255])).unwrap()).collect();
    let look = |n: usize| Look { first: hashes[n].into(), second: None, frame: [8, 8], drawn: false };
    let (ctx, mut loupe) = (egui::Context::default(), Loupe::default());
    for n in [0, 1, 2, 0, 2] {
        assert!(matches!(shown(&mut loupe, &ctx, &store, look(n), all(8.0, 8.0), 1.0).whole, Ok(Some(_))));
        assert_eq!(loupe.looks.len(), 1);
    }
    let missing = Look { first: Blake3::from_bytes([9; 32]).into(), ..look(0) };
    let said = shown(&mut loupe, &ctx, &store, missing, all(8.0, 8.0), 1.0);
    assert_eq!(said.whole, Err("This picture's data is missing"));
    assert!(loupe.looks[0].fault.unwrap().1.is_finite(), "it may come back");
    let broken = store.insert(b"\x89PNG\r\n\x1a\nbroken").unwrap();
    let said = shown(&mut loupe, &ctx, &store, Look { first: broken.into(), ..look(0) }, all(8.0, 8.0), 1.0);
    assert_eq!(said.whole, Err("This picture can't be shown"));
    assert!(loupe.looks[0].fault.unwrap().1.is_infinite(), "and this one never will");
}

#[test]
fn what_nobody_looks_at_any_more_is_stopped() {
    let mut store = AssetStore::default();
    let hash = store.insert(&png(64, 64, place)).unwrap();
    let read = |picture: Picture| store.preview_read(&asset(picture));
    let look = Look { first: hash.into(), second: None, frame: [64, 64], drawn: false };
    let job = Job { want: Want::Piece(look, whole(plain([64, 64]), 2048)), sources: vec![read(hash.into()).unwrap()], cancel: Default::default() };
    job.cancel.cancel();
    assert!(Maker::default().make(&job).is_err());
    let (ctx, mut loupe) = (egui::Context::default(), Loupe::default());
    loupe.begin(&ctx);
    loupe.show(&ctx, look, all(64.0, 64.0), 1.0, read);
    let cancel = loupe.busy.as_ref().unwrap().1.clone();
    loupe.begin(&ctx);
    loupe.end();
    assert!(cancel.check().is_err() || loupe.settled());
    // Asked for again, it comes, whatever became of the first try.
    assert!(matches!(shown(&mut loupe, &ctx, &store, look, all(64.0, 64.0), 1.0).whole, Ok(Some(_))));
}

/// Two of about as many pixels, one lying and one standing: neither is made smaller to fit the other.
#[test]
fn two_pictures_of_another_shape_both_keep_their_own_pixels() {
    let mut store = AssetStore::default();
    let sizes = [[301, 172], [186, 272]];
    let frame = frame_of(sizes).unwrap();
    assert_eq!((frame, frame_of([])), ([301, 272], None));
    for size @ [w, h] in sizes {
        let hash = store.insert(&png(w, h, place)).unwrap();
        let (pixels, _) = made(&store, Look { first: hash.into(), second: None, frame, drawn: false }, whole(plain(frame), 2048));
        let stands = placed(size, frame);
        assert_eq!(stands.size(), Vec2::new(w as f32, h as f32));
        let (left, top) = (stands.left() as u32, stands.top() as u32);
        for (x, y) in [(0, 0), (1, 0), (90, 101), (w - 1, h - 1)] {
            let [r, g, b, _] = place(x, y);
            assert_eq!(pixels[((top + y) * frame[0] + left + x) as usize], Color32::from_rgb(r, g, b), "{size:?} at {x}, {y}");
        }
    }
}

#[test]
fn how_large_a_picture_is_comes_from_the_picture() {
    let mut store = AssetStore::default();
    let hash = store.insert(&png(30, 20, place)).unwrap();
    let (ctx, mut loupe) = (egui::Context::default(), Loupe::default());
    let until = Instant::now() + Duration::from_secs(60);
    let size = |loupe: &mut Loupe, hash: Blake3, told| loop {
        loupe.begin(&ctx);
        let size = loupe.size(&ctx, hash.into(), told, |hash| store.preview_read(&asset(hash)));
        loupe.end();
        if size != Ok(None) {
            return size;
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(2));
    };
    assert_eq!(size(&mut loupe, hash, Some([40, 40])), Ok(Some([40, 40])), "nothing is read for one that is recorded");
    assert!(loupe.busy.is_none() && loupe.sizes.is_empty());
    assert_eq!(size(&mut loupe, hash, None), Ok(Some([30, 20])));
    assert_eq!(size(&mut loupe, hash, Some([40, 40])), Ok(Some([30, 20])), "what it is counts for more than what was recorded");
    let missing = Blake3::from_bytes([9; 32]);
    assert_eq!(size(&mut loupe, missing, None), Err("This picture's data is missing"));
    assert!(loupe.sizes.last().unwrap().fault.unwrap().1.is_finite(), "it may come back");
    assert_eq!(size(&mut loupe, hash, None), Ok(Some([30, 20])));
    assert_eq!(loupe.sizes.len(), 1, "it is asked for again when it is next looked at");
    // Nobody waits for it any more.
    loupe.sizes.clear();
    loupe.begin(&ctx);
    assert_eq!(loupe.size(&ctx, hash.into(), None, |hash| store.preview_read(&asset(hash))), Ok(None));
    let cancel = loupe.busy.as_ref().unwrap().1.clone();
    loupe.end();
    assert!(cancel.check().is_ok());
    loupe.close();
    assert!(cancel.check().is_err() && loupe.sizes.is_empty());
    // However many are looked at, no more than a few are remembered.
    for n in 0..200u8 {
        loupe.sizes.push(Measured { picture: Blake3::from_bytes([n; 32]).into(), size: Some([1, 1]), fault: None, used: false });
        loupe.end();
    }
    assert_eq!(loupe.sizes.len(), MAX_SIZES);
}

#[test]
fn a_browser_says_what_it_cannot_show() {
    let why = |len, drawing, size| refused(len, drawing, || Ok(size)).err().map(|fault| fault.why);
    assert_eq!(why(INLINE_BYTES, false, [4096, 4096]), None);
    let large = Some("This picture is too large to show here");
    assert_eq!([why(INLINE_BYTES + 1, false, [1, 1]), why(10, false, [4097, 4096]), why(10, false, [u32::MAX; 2])], [large; 3]);
    assert!(why(2048, true, [20, 10]).unwrap().contains("SVG"), "a small drawing isn't too large");
}

/// One file can be on the canvas from before profiles were applied and added again since: each is
/// shown large in the colours its card has, and they can be compared.
#[test]
fn a_picture_with_and_without_its_profile_keeps_its_own_colours() {
    let mut store = AssetStore::default();
    let hash = store.insert(&nodecraft_media::display_p3_png(8, 8, [200, 100, 50]).unwrap()).unwrap();
    let (before, now) = (Picture::from(hash), Picture::from(&asset(Picture { hash, converts_colors: true })));
    assert_ne!(before, now);
    let look = |first, second| Look { first, second, frame: [8, 8], drawn: false };
    let color = |first| made(&store, look(first, None), whole(plain([8, 8]), 2048)).0[0];
    assert_eq!(color(before), Color32::from_rgb(200, 100, 50));
    assert!(color(now).r() > 210 && color(now).b() < 40, "{:?}", color(now));
    // Also in one viewer, which keeps what it decoded.
    let mut maker = Maker::default();
    let part = whole(plain([8, 8]), 2048);
    for picture in [before, now, before] {
        let sources = vec![store.preview_read(&asset(picture)).unwrap()];
        let made = maker.make(&Job { want: Want::Piece(look(picture, None), part), sources, cancel: Default::default() }).ok().unwrap();
        assert_eq!(made.image.unwrap().pixels[0], color(picture));
    }
    assert!(made(&store, look(before, Some((now, 1))), part).1.unwrap() > 10);
}
