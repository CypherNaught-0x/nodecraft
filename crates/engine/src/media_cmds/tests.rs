use super::*;
use crate::Session;
use crate::import::{Incoming, import_files};
use nodecraft_exec::staleness;
use nodecraft_graph::{Canvas, Change, Position, Project};
use nodecraft_types::ProjectId;

const C: CanvasId = CanvasId::from_bytes([1; 16]);
const AT: Position = Position { x: 0.0, y: 0.0 };

fn id(n: u8) -> NodeId {
    NodeId::from_bytes([n; 16])
}

fn session(files: &[&[u8]]) -> Session {
    let mut project = Project::new(ProjectId::from_bytes([0; 16]), "Media").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let mut session = Session::new(project).unwrap();
    let files: Vec<_> = files.iter().map(|bytes| Incoming { name: "file", bytes }).collect();
    let ids: Vec<_> = (1..=files.len() as u8).map(id).collect();
    import_files(&mut session, C, AT, 300.0, &files, &ids).unwrap();
    session
}

fn asset(session: &Session, node: u8) -> AssetRef {
    match session.document().canvases().get(&C).unwrap().nodes().get(&id(node)).unwrap().params.get(ASSET) {
        Some(Value::Media(asset)) => asset.clone(),
        other => panic!("no asset: {other:?}"),
    }
}

/// The image as an older version recorded it: the profile's presence, but not its use.
fn from_an_older_version(session: &mut Session) {
    let mut old = asset(session, 1);
    old.meta.color_profile = None;
    session.dispatch("node.param_set", &json!({"canvas": C, "id": id(1), "name": ASSET, "value": Value::Media(old)})).unwrap();
}

#[test]
fn an_added_image_is_converted_and_an_older_one_keeps_its_colours_until_asked() {
    let bytes = nodecraft_media::display_p3_png(4, 4, [200, 100, 50]).unwrap();
    let mut s = session(&[&bytes]);
    let added = asset(&s, 1);
    assert_eq!((added.meta.color_space, added.meta.color_profile), (Some(ColorSpace::IccProfile), Some(ColorProfile::DisplayP3)));
    let shown = |asset: &AssetRef| nodecraft_format::decode_image(&asset.meta, &bytes, &Default::default()).unwrap().1.into_rgba8().get_pixel(0, 0).0;
    let converted = shown(&added);
    assert!(converted[0] > 210 && converted[2] < 40, "{converted:?}");

    from_an_older_version(&mut s);
    let before = s.document().clone();
    assert_eq!(shown(&asset(&s, 1)), [200, 100, 50, 255], "an image from before keeps the pixels it had");
    let node = |s: &Session| s.document().canvases().get(&C).unwrap().nodes().get(&id(1)).unwrap().clone();
    assert!(profile_unused(&node(&s)));

    let params = json!({"canvas": C, "id": id(1)});
    s.enabled("image.use_profile", &params).unwrap();
    assert_eq!(s.dispatch("image.use_profile", &params).unwrap(), json!({"profile": "display_p3", "changed": true}));
    assert_eq!(asset(&s, 1), added);
    assert!(!profile_unused(&node(&s)));
    let revision = s.revision();
    assert_eq!(s.dispatch("image.use_profile", &params).unwrap(), json!({"profile": "display_p3", "changed": false}));
    assert_eq!(s.revision(), revision, "nothing to do is no edit");
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.document(), &before, "one undo step");
    s.dispatch("edit.redo", &json!({})).unwrap();
    s.dispatch("image.use_profile", &json!({"canvas": C, "id": id(1), "apply": false})).unwrap();
    assert_eq!(asset(&s, 1).meta.color_profile, None);
}

/// Using a profile changes the pixels, so what was made from the image is out of date; an image
/// saved before profiles were applied hashes exactly as it did.
#[test]
fn the_profile_is_part_of_the_hash_of_what_is_made_from_the_image() {
    let bytes = nodecraft_media::display_p3_png(4, 4, [200, 100, 50]).unwrap();
    let mut s = session(&[&bytes]);
    s.dispatch("node.create", &json!({"canvas": C, "id": id(2), "kind": "image.blur", "pos": {"x": 0, "y": 0}})).unwrap();
    s.dispatch(
        "edge.connect",
        &json!({"canvas": C, "edge": {"id": nodecraft_types::EdgeId::from_bytes([3; 16]), "from": {"node": id(1), "port": "out"}, "to": {"node": id(2), "port": "image"}, "order": 0}}),
    )
    .unwrap();
    let hash = |s: &Session| staleness::input_hash(s.document().canvases().get(&C).unwrap(), s.kinds(), id(2)).unwrap();
    let applied = hash(&s);
    from_an_older_version(&mut s);
    assert_ne!(hash(&s), applied);
}

#[test]
fn an_image_without_a_usable_profile_says_so() {
    let plain = nodecraft_media::encode_png(2, 2, &[9; 16], &Default::default()).unwrap();
    let mut s = session(&[&plain, b"some text"]);
    let error = s.dispatch("image.use_profile", &json!({"canvas": C, "id": id(1)})).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert!(s.dispatch("image.use_profile", &json!({"canvas": C, "id": id(2)})).is_err());
    assert!(s.dispatch("image.use_profile", &json!({"canvas": C, "id": id(9)})).is_err());
}

/// A profile that can't be applied is recorded as looked at, so nothing offers to use it.
#[test]
fn an_added_image_whose_profile_cannot_be_used_is_not_offered_it() {
    let bytes = nodecraft_media::unusable_profile_png().unwrap();
    let mut s = session(&[&bytes]);
    let added = asset(&s, 1);
    assert_eq!((added.meta.color_space, added.meta.color_profile), (Some(ColorSpace::IccProfile), Some(ColorProfile::Unsupported)));
    assert!(!added.meta.converts_colors());
    assert!(!profile_unused(s.document().canvases().get(&C).unwrap().nodes().get(&id(1)).unwrap()));
    let error = s.dispatch("image.use_profile", &json!({"canvas": C, "id": id(1)})).unwrap_err();
    assert_eq!(error.message, "this image has no RGB color profile NodeCraft can use");
    let ignored = s.dispatch("image.use_profile", &json!({"canvas": C, "id": id(1), "apply": false})).unwrap();
    assert_eq!(ignored, json!({"profile": "unsupported", "changed": false}));
    assert_eq!(asset(&s, 1), added);
}

/// An image that is `width` by `height` as far as its reference says; its bytes are never read.
fn photo(s: &mut Session, node: u8, width: u32, height: u32) {
    let meta = nodecraft_types::MediaMeta { width: Some(width), height: Some(height), ..Default::default() };
    let value = Value::Media(AssetRef { hash: nodecraft_types::Blake3::from_bytes([node; 32]), mime: "image/jpeg".parse().unwrap(), meta });
    s.dispatch("node.create", &json!({"canvas": C, "id": id(node), "kind": "source.image", "pos": {"x": 0, "y": 0}})).unwrap();
    s.dispatch("node.param_set", &json!({"canvas": C, "id": id(node), "name": ASSET, "value": value})).unwrap();
}

fn connect(s: &mut Session, edge: u8, from: u8, to: (u8, &str)) {
    let edge = json!({"id": EdgeId::from_bytes([edge; 16]), "from": {"node": id(from), "port": "out"}, "to": {"node": id(to.0), "port": to.1}, "order": 0});
    s.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
}

/// Past a bypassed card the photo is the one wired into it, whatever that card last made.
#[test]
fn a_large_photo_is_found_through_a_bypassed_card() {
    let mut s = session(&[]);
    photo(&mut s, 1, 8064, 6048);
    for n in [2, 3] {
        s.dispatch("node.create", &json!({"canvas": C, "id": id(n), "kind": "image.blur", "pos": {"x": 600, "y": 0}})).unwrap();
    }
    connect(&mut s, 4, 1, (2, "image"));
    connect(&mut s, 5, 2, (3, "image"));
    let found = |s: &Session| large_photo(s.document().canvases().get(&C).unwrap(), s.kinds(), id(3));
    assert_eq!(found(&s), None, "the card before it has made nothing yet");
    s.dispatch("node.bypass_set", &json!({"canvas": C, "nodes": [id(2)], "bypassed": true})).unwrap();
    assert_eq!(found(&s), Some(LargePhoto { edge: EdgeId::from_bytes([5; 16]), percent: 58 }));
}

#[test]
fn reducing_puts_a_resize_card_between_the_photo_and_the_card_that_refuses_it() {
    let mut s = session(&[]);
    photo(&mut s, 1, 8064, 6048);
    s.dispatch("node.create", &json!({"canvas": C, "id": id(2), "kind": "image.blur", "pos": {"x": 600, "y": 0}})).unwrap();
    let ask = json!({"canvas": C, "id": id(2), "resize": id(9), "edge": EdgeId::from_bytes([9; 16]), "pos": {"x": 300, "y": 0}});
    assert!(s.dispatch("image.reduce", &ask).is_err(), "nothing is connected");
    connect(&mut s, 3, 1, (2, "image"));
    let found = large_photo(s.document().canvases().get(&C).unwrap(), s.kinds(), id(2)).unwrap();
    assert_eq!(found, LargePhoto { edge: EdgeId::from_bytes([3; 16]), percent: 58 });
    let before = s.document().clone();
    s.enabled("image.reduce", &ask).unwrap();
    s.dispatch("image.reduce", &ask).unwrap();
    let canvas = s.document().canvases().get(&C).unwrap();
    let mut wires: Vec<_> = canvas.edges().values().map(|e| (e.from.node, e.to.node)).collect();
    wires.sort();
    assert_eq!(wires, [(id(1), id(9)), (id(9), id(2))]);
    assert!(canvas.edges().contains_key(&EdgeId::from_bytes([3; 16])), "the card keeps its connection, so its order and settings hold");
    assert_eq!(canvas.nodes().get(&id(9)).unwrap().params.get("factor"), Some(&Value::Number(Number::new(0.58).unwrap())));
    assert!(large_photo(canvas, s.kinds(), id(2)).is_none(), "the resized photo isn't there yet, and isn't large");
    assert!(s.dispatch("image.reduce", &ask).is_err(), "nothing left to reduce");
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.document(), &before, "one undo step");
}

#[test]
fn a_photo_is_reduced_no_further_than_it_has_to_be() {
    for (width, height) in [(4097, 4096), (6000, 4000), (8064, 6048), (8192, 6144), (16384, 1025)] {
        let percent = reducing(width, height).unwrap();
        let area = |percent: u32| (f64::from(width) * f64::from(percent) / 100.0).round() * (f64::from(height) * f64::from(percent) / 100.0).round();
        assert!(area(percent) <= 16_777_216.0 && area(percent + 1) > 16_777_216.0, "{width}x{height}: {percent}");
    }
    assert_eq!(reducing(4096, 4096), None);
    for (width, height) in [(8192, 6145), (12000, 9000), (16384, 16384), (u32::MAX, u32::MAX)] {
        assert_eq!(reducing(width, height), None, "a Resize card doesn't take {width}x{height}");
    }
}

#[test]
fn a_photo_no_card_takes_is_not_reduced() {
    let mut s = session(&[]);
    photo(&mut s, 1, 12000, 9000);
    for (n, kind) in [(2, "image.blur"), (3, "image.resize")] {
        s.dispatch("node.create", &json!({"canvas": C, "id": id(n), "kind": kind, "pos": {"x": 600, "y": 0}})).unwrap();
        connect(&mut s, n, 1, (n, "image"));
        assert_eq!(large_photo(s.document().canvases().get(&C).unwrap(), s.kinds(), id(n)), None, "{kind}");
        let ask = json!({"canvas": C, "id": id(n), "resize": id(9), "edge": EdgeId::from_bytes([9; 16]), "pos": {"x": 300, "y": 0}});
        let error = s.dispatch("image.reduce", &ask).unwrap_err();
        assert!(error.message.contains("more than 50 megapixels") && error.message.contains("another app"), "{error:?}");
    }
    assert_eq!(s.document().canvases().get(&C).unwrap().nodes().len(), 3);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn busy_storage_is_not_an_unreadable_image() {
    use crate::export::busy::{on_disk, while_busy};
    let bytes = nodecraft_media::display_p3_png(4, 4, [20, 100, 50]).unwrap();
    let mut s = session(&[&bytes]);
    from_an_older_version(&mut s);
    let dir = tempfile::tempdir().unwrap();
    let assets = on_disk(dir.path(), &[&bytes]);
    let run = || {
        let context = Context { assets: &assets, ..s.context(crate::commands::Phase::Dispatch) };
        (context.commands.get("image.use_profile")?.run)(&context, &json!({"canvas": C, "id": id(1)}))
    };
    assert_eq!(while_busy(&assets, None, run).err(), Some(crate::export::storage_busy()));
    assert!(run().is_ok());
}
