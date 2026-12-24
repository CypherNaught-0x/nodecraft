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
