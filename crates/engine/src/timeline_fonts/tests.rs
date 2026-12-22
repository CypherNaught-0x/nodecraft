use nodecraft_types::ErrorKind;
use serde_json::{Value as Json, json};

const CANVAS: &str = "00000000-0000-7000-8000-000000000001";
const TIMELINE: &str = "00000000-0000-7000-8000-000000000002";

fn session() -> crate::Session {
    let (canvas, id) = (CANVAS.parse().unwrap(), "00000000-0000-7000-8000-000000000003".parse().unwrap());
    let mut project = nodecraft_graph::Project::new(id, "P").unwrap();
    nodecraft_graph::Change::AddCanvas { canvas: nodecraft_graph::Canvas::new(canvas, "C") }.apply(&mut project).unwrap();
    let mut s = crate::Session::new(project).unwrap();
    s.dispatch("node.create", &json!({"canvas": CANVAS, "id": TIMELINE, "kind": nodecraft_nodes::timeline::ID, "pos": {"x": 0, "y": 0}})).unwrap();
    s
}

/// The bundled font under a name of its own.
fn lito() -> Vec<u8> {
    let mut bytes = include_bytes!("../../../../assets/fonts/Lato-Regular.ttf").to_vec();
    for (from, to) in [(&b"\0L\0a\0t\0o"[..], &b"\0L\0i\0t\0o"[..]), (b"Lato", b"Lito")] {
        let mut at = 0;
        while let Some(found) = bytes[at..].windows(from.len()).position(|w| w == from) {
            bytes[at + found..at + found + from.len()].copy_from_slice(to);
            at += found + from.len();
        }
    }
    bytes
}

fn fonts(s: &mut crate::Session) -> Json {
    s.dispatch("timeline.list", &json!({"canvas": CANVAS, "id": TIMELINE})).unwrap()["fonts"].clone()
}

#[test]
fn a_timeline_card_holds_fonts_for_its_captions() {
    let mut s = session();
    assert_eq!(fonts(&mut s), json!([]));
    let canvas = CANVAS.parse().unwrap();
    let id = TIMELINE.parse().unwrap();
    assert_eq!(super::import(&mut s, canvas, id, &lito()).unwrap(), "Lito");
    let held = fonts(&mut s);
    assert_eq!((held[0]["name"].clone(), held[0]["font"]["mime"].clone(), held.as_array().unwrap().len()), (json!("Lito"), json!("font/ttf"), 1));
    // The render is planned with it.
    let node = &s.document().canvases()[&canvas].nodes()[&id];
    assert_eq!(nodecraft_nodes::layers::fonts(node).len(), 1);
    // One undo step each way.
    s.dispatch("timeline.font_remove", &json!({"canvas": CANVAS, "id": TIMELINE, "name": "lito"})).unwrap();
    assert_eq!(fonts(&mut s), json!([]));
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(fonts(&mut s), held);
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(fonts(&mut s), json!([]));

    let on = |extra: Json| {
        let mut params = json!({"canvas": CANVAS, "id": TIMELINE});
        params.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        params
    };
    let gone = s.dispatch("timeline.font_remove", &on(json!({"name": "Lito"}))).unwrap_err();
    assert_eq!(gone.kind, ErrorKind::NotFound);
    let missing = s.dispatch("timeline.font_add", &on(json!({"font": {"hash": "ab".repeat(32), "mime": "font/ttf"}}))).unwrap_err();
    assert_eq!(missing.kind, ErrorKind::NotFound);
    let revision = s.revision();
    assert!(super::import(&mut s, canvas, id, b"not a font").is_err());
    let lato = include_bytes!("../../../../assets/fonts/Lato-Regular.ttf");
    assert!(super::import(&mut s, canvas, id, lato).unwrap_err().message.contains("built in"));
    assert_eq!(s.revision(), revision, "a refused font changes nothing");
}
