//! Files with an embedded colour profile, large photos and clips that need converting go on as chosen
//! results do, and their cards offer what a card made of such a file offers.
use super::*;
use nodecraft_engine::{convert_cmds, media_cmds};
use nodecraft_types::{ColorProfile, ColorSpace, MediaMeta};

/// Blurs one picture.
const BLUR: NodeId = NodeId::from_bytes([0x61; 16]);

/// A card whose results are `files`, as a run records them: by hash, with how their colours are read and
/// nothing else about them.
fn painted(id: NodeId, files: &[Vec<u8>], mime: &str) -> Node {
    let value = |bytes: &Vec<u8>| {
        let Value::Media(mut file) = asset(bytes, mime) else { panic!("a file") };
        file.meta.color_profile = nodecraft_format::image_color_profile(bytes);
        Value::Media(file)
    };
    let results = files.iter().zip(1..).map(|(bytes, k)| (g(0x60 + k), vec![value(bytes)])).collect();
    made(id, "Painted", vec![port("out", Modality::Image, false)], results)
}

/// Those results, wired into a Blur card.
fn blurred(files: &[Vec<u8>], mime: &str) -> Fixture {
    let mut f = fixture_with(|kinds| {
        vec![painted(n(0x62), files, mime), kinds.get("image.blur").unwrap().instantiate_instance(BLUR, Default::default(), &Default::default()).unwrap()]
    });
    for bytes in files {
        f.s.import_asset(bytes).unwrap();
    }
    wire(&mut f.s, (n(0x62), "out"), (BLUR, "image"), 0);
    f
}

fn sources(answer: &Json) -> Vec<NodeId> {
    answer["sources"].as_array().unwrap().iter().map(|source| serde_json::from_value(source["id"].clone()).unwrap()).collect()
}

fn described(s: &Session, card: NodeId) -> MediaMeta {
    match &canvas(s).nodes()[&card].params["asset"] {
        Value::Media(file) => file.meta.clone(),
        other => panic!("no file: {other:?}"),
    }
}

/// The first pixel as the app shows it.
fn shown(meta: &MediaMeta, bytes: &[u8]) -> [u8; 4] {
    nodecraft_format::decode_image(meta, bytes, &Default::default()).unwrap().1.into_rgba8().get_pixel(0, 0).0
}

#[test]
fn a_chosen_picture_keeps_its_colours_and_its_profile_can_be_ignored() {
    let p3 = nodecraft_media::display_p3_png(4, 4, [200, 100, 50]).unwrap();
    let gray = nodecraft_media::unusable_profile_png().unwrap();
    let mut f = blurred(&[p3.clone(), gray, png(3)], "image/png");
    let result = match &canvas(&f.s).nodes()[&n(0x62)].history[0].outputs[0] {
        Value::Media(file) => file.meta.clone(),
        other => panic!("no file: {other:?}"),
    };
    let cards = sources(&go(&mut f.s, chosen(n(0x62), &[0x61, 0x62, 0x63])));
    let [wide, odd, plain] = [0, 1, 2].map(|k| described(&f.s, cards[k]));
    assert_eq!((wide.color_space, wide.color_profile), (Some(ColorSpace::IccProfile), Some(ColorProfile::DisplayP3)));
    assert_eq!((wide.width, wide.height), (Some(4), Some(4)));
    assert_eq!(shown(&wide, &p3), shown(&result, &p3), "as the result was shown");
    assert_ne!(shown(&wide, &p3), [200, 100, 50, 255]);
    assert_eq!(odd.color_profile, Some(ColorProfile::Unsupported), "nothing offers a profile that can't be used");
    assert_eq!((plain.width, plain.color_profile), (Some(4), None));

    // Its menu switches the profile off and on, as for a file that was added.
    let ask = |apply: bool| json!({"canvas": C, "id": cards[0], "apply": apply});
    f.s.dispatch("image.use_profile", &ask(false)).unwrap();
    assert!(media_cmds::profile_unused(&canvas(&f.s).nodes()[&cards[0]]));
    assert_eq!(shown(&described(&f.s, cards[0]), &p3), [200, 100, 50, 255]);
    f.s.dispatch("image.use_profile", &ask(true)).unwrap();
    assert_eq!(described(&f.s, cards[0]), wide);
}

/// A photo from before profiles were used was shown without; going on with it changes nothing about that.
#[test]
fn a_result_whose_profile_wasnt_used_goes_on_without_it() {
    let p3 = nodecraft_media::display_p3_png(4, 4, [200, 100, 50]).unwrap();
    let mut f = fixture_with(|_| vec![made(n(0x62), "Old", vec![port("out", Modality::Image, false)], vec![(g(0x61), vec![asset(&p3, "image/png")])])]);
    f.s.import_asset(&p3).unwrap();
    let card = sources(&go(&mut f.s, chosen(n(0x62), &[0x61])))[0];
    assert_eq!(described(&f.s, card).color_profile, None);
    assert!(media_cmds::profile_unused(&canvas(&f.s).nodes()[&card]), "but it is offered");
}

#[test]
fn a_file_that_isnt_what_it_says_goes_on_as_it_is() {
    let broken = b"\x89PNG\r\n\x1a\nnothing more".to_vec();
    let mut f = blurred(std::slice::from_ref(&broken), "image/png");
    let card = sources(&go(&mut f.s, chosen(n(0x62), &[0x61])))[0];
    assert_eq!(canvas(&f.s).nodes()[&card].params["asset"], asset(&broken, "image/png"));
}

#[test]
fn large_photos_that_were_chosen_are_offered_to_be_reduced() {
    let photos: Vec<_> = [(8064, 6048), (5712, 4284)].map(|size| nodecraft_media::photo_jpeg((16, 16), size, false).unwrap()).into();
    let mut f = blurred(&photos, "image/jpeg");
    let large = |f: &Fixture| media_cmds::large_photo(canvas(&f.s), f.s.kinds(), BLUR);
    assert_eq!(large(&f), None, "a result says nothing about its size");

    // One, straight into the card.
    go(&mut f.s, chosen(n(0x62), &[0x61]));
    assert_eq!(large(&f).unwrap().percent, 58);
    f.s.dispatch("edit.undo", &json!({})).unwrap();

    // Both, through a Batch: one Resize card for all of them, by the largest.
    go(&mut f.s, chosen(n(0x62), &[0x62, 0x61]));
    assert_eq!(large(&f).unwrap().percent, 58);
    let ask = json!({"canvas": C, "id": BLUR, "resize": n(0x63), "edge": EdgeId::from_bytes([0x63; 16]), "pos": {"x": 300, "y": 0}});
    f.s.dispatch("image.reduce", &ask).unwrap();
    assert_eq!(into(&f.s, n(0x63), "image"), [(NEW, "item".into(), 0)]);
    assert_eq!(into(&f.s, BLUR, "image").iter().map(|wire| wire.0).collect::<Vec<_>>(), [n(0x63)]);
    assert_eq!(large(&f), None);
}

/// Two clips behind a Batch that a Trim video card edits.
#[test]
fn a_chosen_clip_that_needs_converting_is_converted_before_the_batch() {
    let trim = n(0x75);
    let mut f = cut();
    f.s.dispatch("node.create", &json!({"canvas": C, "id": trim, "kind": "video.trim", "pos": {"x": 0, "y": 0}})).unwrap();
    wire(&mut f.s, (n(0x71), "out"), (trim, "video"), 0);
    let cards = sources(&go(&mut f.s, chosen(n(0x71), &[0x81, 0x82])));
    let ask = |k: usize| json!({"canvas": C, "id": cards[k], "convert": n(0x90 + k as u8), "edge": EdgeId::from_bytes([0x90 + k as u8; 16]), "pos": {"x": 300, "y": 40}});
    let before = f.s.document().clone();
    assert_eq!(f.s.dispatch("video.convert", &ask(1)).unwrap()["moved"], 1);
    assert_eq!(into(&f.s, NEW, "in").iter().map(|wire| wire.0).collect::<Vec<_>>(), [cards[0], n(0x91)], "in its place");
    assert_eq!(convert_cmds::conversion(canvas(&f.s), cards[1]), Some(n(0x91)));
    f.s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(f.s.document(), &before);

    // The Batch also feeds a card that isn't an editor: it goes on with the original.
    let writes = json!({"canvas": C, "id": n(0x76), "kind": nodecraft_nodes::export::ID, "pos": {"x": 0, "y": 0}});
    f.s.dispatch("node.create", &writes).unwrap();
    wire(&mut f.s, (NEW, "item"), (n(0x76), "video"), 0);
    assert!(!convert_cmds::keeps_original(canvas(&f.s), cards[1]), "it isn't converted yet");
    assert_eq!(f.s.dispatch("video.convert", &ask(1)).unwrap()["moved"], 0);
    assert!(convert_cmds::keeps_original(canvas(&f.s), cards[1]), "asking again changes nothing");
    assert_eq!(into(&f.s, NEW, "in").iter().map(|wire| wire.0).collect::<Vec<_>>(), cards);
}
