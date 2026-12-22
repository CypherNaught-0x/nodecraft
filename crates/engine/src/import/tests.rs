use super::*;
use nodecraft_graph::{Canvas, Change, Node, Project};
use nodecraft_types::{ProjectId, Value};
use serde_json::json;

const C: CanvasId = CanvasId::from_bytes([1; 16]);

fn session() -> Session {
    let mut project = Project::new(ProjectId::from_bytes([0; 16]), "Import").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    Session::new(project).unwrap()
}

fn ids(n: u8) -> Vec<NodeId> {
    (1..=n).map(|i| NodeId::from_bytes([i; 16])).collect()
}

fn png() -> Vec<u8> {
    nodecraft_media::encode_png(3, 2, &[200; 3 * 2 * 4], &Limits::default()).unwrap()
}

fn node(s: &Session, id: NodeId) -> &Node {
    s.document().canvases().get(&C).unwrap().nodes().get(&id).unwrap()
}

const AT: Position = Position { x: 10.0, y: 20.0 };

fn video_bytes(duration: u32) -> Vec<u8> {
    let boxed = |kind: &[u8; 4], body: &[u8]| [u32::try_from(body.len() + 8).unwrap().to_be_bytes().as_slice(), kind, body].concat();
    let mut header = vec![0; 100];
    header[12..16].copy_from_slice(&1000u32.to_be_bytes());
    header[16..20].copy_from_slice(&duration.to_be_bytes());
    [boxed(b"ftyp", b"isom\0\0\x02\0isom"), boxed(b"moov", &boxed(b"mvhd", &header))].concat()
}

#[test]
fn probed_movie_metadata_is_bound_to_the_input_and_only_fills_unknown_fields() {
    let bytes = video_bytes(0);
    let hash = nodecraft_types::Blake3::from_bytes(*blake3::hash(&bytes).as_bytes());
    let proof = ProbedMovie { hash, meta: MediaMeta { duration_ms: Some(500), width: Some(64), height: Some(48), ..Default::default() } };
    let mut s = session();
    let files = [Incoming { name: "Fragmented", bytes: &bytes }, Incoming { name: "Notes", bytes: b"Public notes" }];
    let before = s.document().clone();
    import_files_with_movies(&mut s, C, AT, 300.0, &files, &ids(2), std::slice::from_ref(&proof)).unwrap();
    let Some(Value::Media(asset)) = node(&s, ids(1)[0]).params.get("asset") else { panic!("video") };
    assert_eq!((asset.meta.duration_ms, asset.meta.width, asset.meta.height), (Some(500), Some(64), Some(48)));
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.document(), &before, "probe enrichment stays in the same atomic import undo step");

    let known = video_bytes(1200);
    let known_hash = nodecraft_types::Blake3::from_bytes(*blake3::hash(&known).as_bytes());
    let another = ProbedMovie { hash: known_hash, ..proof.clone() };
    let imported = import_media_with_movie(&mut s, &Incoming { name: "Known", bytes: &known }, Some(&another)).unwrap();
    assert_eq!(imported.meta.duration_ms, Some(1200), "a native probe cannot overwrite known header facts");
    let unknown = import_media_with_movie(&mut s, &Incoming { name: "Fragmented", bytes: &bytes }, Some(&another)).unwrap();
    assert_eq!(unknown.meta.duration_ms, None, "another video's metadata cannot be borrowed");
    let image = png();
    let image_proof = ProbedMovie { hash: nodecraft_types::Blake3::from_bytes(*blake3::hash(&image).as_bytes()), ..proof };
    let imported = import_media_with_movie(&mut s, &Incoming { name: "Image", bytes: &image }, Some(&image_proof)).unwrap();
    assert_eq!(imported.meta.duration_ms, None, "only video fields are enriched");
}

#[test]
fn text_and_images_become_source_nodes_in_a_row_as_one_undo_step() {
    let mut s = session();
    let before = s.document().clone();
    let image = png();
    let files = [Incoming { name: "notes.txt", bytes: "A forest at dawn".as_bytes() }, Incoming { name: "photo.png", bytes: &image }];
    let imported = import_files(&mut s, C, AT, 300.0, &files, &ids(2)).unwrap();
    assert_eq!(imported, Imported { nodes: ids(2), ..Default::default() });
    let text = node(&s, ids(2)[0]);
    assert_eq!((text.kind.as_str(), text.params.get("text")), ("source.text", Some(&Value::Text("A forest at dawn".into()))));
    assert_eq!((text.pos.x, text.pos.y), (10.0, 20.0));
    let picture = node(&s, ids(2)[1]);
    assert_eq!(picture.kind, "source.image");
    assert_eq!(picture.pos.x, 310.0);
    let Some(Value::Media(asset)) = picture.params.get("asset") else { panic!("an asset parameter") };
    assert_eq!((asset.mime.essence(), asset.meta.width, asset.meta.height), ("image/png", Some(3), Some(2)));
    // What the header proves travels with the asset (#393).
    let facts = (asset.meta.has_alpha, asset.meta.bits_per_channel, asset.meta.color_space);
    assert_eq!(facts, (Some(true), Some(8), Some(nodecraft_types::ColorSpace::Untagged)));
    assert!(s.assets().get(&asset.hash).is_some(), "the bytes are in the project's asset store");
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.document(), &before, "one undo removes them all");
}

#[test]
fn utf16_and_bom_text_is_decoded() {
    let mut s = session();
    let mut le = vec![0xFF, 0xFE];
    le.extend("Hé".encode_utf16().flat_map(u16::to_le_bytes));
    let mut be = vec![0xFE, 0xFF];
    be.extend("Ünï".encode_utf16().flat_map(u16::to_be_bytes));
    let bom = b"\xEF\xBB\xBFplain\x0Cpage two".to_vec();
    let files = [Incoming { name: "le.txt", bytes: &le }, Incoming { name: "be.txt", bytes: &be }, Incoming { name: "bom.txt", bytes: &bom }];
    import_files(&mut s, C, AT, 300.0, &files, &ids(3)).unwrap();
    let texts: Vec<_> = ids(3).into_iter().map(|id| node(&s, id).params.get("text").cloned()).collect();
    assert_eq!(texts, [Some(Value::Text("Hé".into())), Some(Value::Text("Ünï".into())), Some(Value::Text("plain\x0Cpage two".into()))]);
}

#[test]
fn files_it_cant_hold_are_skipped_with_a_reason_and_the_rest_still_arrive() {
    let mut s = session();
    let huge_text = "x".repeat(MAX_DROP_TEXT_BYTES + 1);
    let broken_png = b"\x89PNG\r\n\x1a\nnot really".to_vec();
    let pdf = b"%PDF-1.7\n".to_vec();
    let files = [
        Incoming { name: "empty", bytes: b"" },
        Incoming { name: "blob.bin", bytes: &[0, 1, 2, 3, 0xFF, 0] },
        Incoming { name: "huge.txt", bytes: huge_text.as_bytes() },
        Incoming { name: "broken.png", bytes: &broken_png },
        Incoming { name: "paper.pdf", bytes: &pdf },
        Incoming { name: "ok.txt", bytes: b"kept" },
    ];
    let imported = import_files(&mut s, C, AT, 300.0, &files, &ids(6)).unwrap();
    assert_eq!(imported.nodes, [ids(6)[5]]);
    assert_eq!(node(&s, ids(6)[5]).pos.x, 10.0, "kept files close up the row");
    let skipped: Vec<_> = imported.skipped.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(skipped, ["empty", "blob.bin", "huge.txt", "broken.png", "paper.pdf"]);
    assert_eq!(imported.notice().unwrap(), "empty wasn't added: the file is empty (and 4 more files weren't).");
    assert!(s.assets().iter().next().is_none(), "nothing half-imported for the skipped media");
}

#[test]
fn nothing_addable_changes_nothing_and_too_many_files_are_capped() {
    let mut s = session();
    let before = s.document().clone();
    let only_bad = import_files(&mut s, C, AT, 300.0, &[Incoming { name: "x", bytes: b"" }], &ids(1)).unwrap();
    assert!(only_bad.nodes.is_empty());
    assert_eq!(s.document(), &before);
    assert!(!s.can_undo(), "no empty undo step");
    let many: Vec<_> = (0..MAX_FILES + 3).map(|_| Incoming { name: "t", bytes: b"t" }).collect();
    let ids: Vec<NodeId> =
        (0..MAX_FILES as u32 + 3).map(|i| NodeId::from_bytes([i.to_le_bytes(), [7; 4], [7; 4], [7; 4]].concat().try_into().unwrap())).collect();
    let imported = import_files(&mut s, C, AT, 300.0, &many, &ids).unwrap();
    assert_eq!((imported.nodes.len(), imported.skipped.len()), (MAX_FILES, 3));
    assert!(import_files(&mut s, C, AT, 300.0, &many, &ids[..2]).is_err(), "an id per file");
}

#[test]
fn a_drops_text_shares_one_budget_and_media_is_only_stored_for_added_nodes() {
    let mut s = session();
    let big = "a".repeat(600 * 1024);
    let image = png();
    let files =
        [Incoming { name: "one.txt", bytes: big.as_bytes() }, Incoming { name: "pic.png", bytes: &image }, Incoming { name: "two.txt", bytes: big.as_bytes() }];
    let imported = import_files(&mut s, C, AT, 300.0, &files, &ids(3)).unwrap();
    assert_eq!(imported.nodes, [ids(3)[0], ids(3)[1]], "the paste fits: one big text and the picture");
    assert_eq!(imported.skipped, [("two.txt".to_owned(), "at most 960 KiB of text can be added at once".to_owned())]);
    assert_eq!(s.assets().len(), 1);
    // Undo, then redo: the picture's bytes are still there for it.
    s.dispatch("edit.undo", &json!({})).unwrap();
    s.dispatch("edit.redo", &json!({})).unwrap();
    let Some(Value::Media(asset)) = node(&s, ids(3)[1]).params.get("asset").cloned() else { panic!("an asset") };
    assert!(s.assets().get(&asset.hash).is_some());
}

#[test]
fn camera_formats_are_kept_without_a_size_and_bad_text_is_refused() {
    let mut s = session();
    // An ISO-BMFF header with the HEIC brand: storable, not decodable here yet.
    let mut heic = vec![0, 0, 0, 24];
    heic.extend(b"ftypheic\0\0\0\0mif1heic");
    heic.extend([0u8; 64]);
    let odd_utf16 = [0xFF, 0xFE, b'h', 0, b'i'];
    let mut late_binary = "ok ".repeat(600).into_bytes();
    late_binary.push(0);
    let files =
        [Incoming { name: "photo.heic", bytes: &heic }, Incoming { name: "odd.txt", bytes: &odd_utf16 }, Incoming { name: "late.txt", bytes: &late_binary }];
    let imported = import_files(&mut s, C, AT, 300.0, &files, &ids(3)).unwrap();
    let skipped: Vec<_> = imported.skipped.iter().map(|(name, why)| (name.as_str(), why.as_str())).collect();
    assert_eq!(skipped, [("odd.txt", "the UTF-16 text ends in half a character"), ("late.txt", "the file has binary data in it, so it isn't text")]);
    let photo = node(&s, ids(3)[0]);
    assert_eq!(photo.kind, "source.image");
    let Some(Value::Media(asset)) = photo.params.get("asset") else { panic!("an asset") };
    assert_eq!((asset.mime.essence(), asset.meta.width), ("image/heic", None));
    assert_eq!(asset.meta, MediaMeta::default(), "nothing is claimed about an image this build can't read");
}

#[test]
fn media_that_doesnt_fit_the_store_is_skipped_before_anything_is_stored() {
    let mut s = session();
    let chunk = |n: u8| {
        let mut bytes = png();
        bytes.extend(vec![n; MAX_MEDIA_BYTES - bytes.len() - 1]);
        bytes
    };
    let (a, b, c, d) = (chunk(1), chunk(2), chunk(3), chunk(4));
    let files = [
        Incoming { name: "a.png", bytes: &a },
        Incoming { name: "b.png", bytes: &b },
        Incoming { name: "c.png", bytes: &c },
        Incoming { name: "d.png", bytes: &d },
    ];
    let imported = import_files(&mut s, C, AT, 300.0, &files, &ids(4)).unwrap();
    assert_eq!(imported.nodes.len(), 3, "48 MiB holds three 16 MiB files");
    assert_eq!(imported.skipped, [("d.png".to_owned(), "the project's media is full (48 MiB)".to_owned())]);
    assert_eq!(s.assets().len(), 3);
}

#[test]
fn text_right_at_the_budget_still_fits_one_paste() {
    let mut s = session();
    let text = "b".repeat(MAX_DROP_TEXT_BYTES);
    let imported = import_files(&mut s, C, AT, 300.0, &[Incoming { name: "full.txt", bytes: text.as_bytes() }], &ids(1)).unwrap();
    assert_eq!(imported.nodes, ids(1), "{:?}", imported.skipped);
}

#[test]
fn hdr394_import_skips_hdr_without_assets_edits_or_text_fallback() {
    for bytes in [b"\x76\x2f\x31\x01".as_slice(), b"#?RGBE\n", b"#?RADIANCE\n"] {
        let mut s = session();
        let before = s.document().clone();
        let revision = s.revision();
        let got = import_files(&mut s, C, AT, 300.0, &[Incoming { name: "sample.dat", bytes }], &ids(1)).unwrap();
        assert!(got.nodes.is_empty());
        assert_eq!(got.notice().unwrap(), "sample.dat wasn't added: HDR images can't be added yet; convert to PNG or JPEG first.");
        assert_eq!(s.document(), &before);
        assert_eq!(s.revision(), revision);
        assert!(s.assets().is_empty());
        assert!(!s.can_undo());
    }
    let mut s = session();
    let before = s.document().clone();
    let got = import_files(
        &mut s,
        C,
        AT,
        300.0,
        &[Incoming { name: "empty", bytes: b"" }, Incoming { name: "sample.hdr", bytes: b"#?RGBE\n" }, Incoming { name: "ok.txt", bytes: b"kept" }],
        &ids(3),
    )
    .unwrap();
    assert_eq!(got.nodes, [ids(3)[2]]);
    assert_eq!(got.skipped[0].1, "the file is empty");
    assert!(got.skipped[1].1.contains("HDR"));
    assert!(s.assets().is_empty());
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.document(), &before);
}

#[test]
fn import_media_stores_one_file_for_a_later_edit_and_refuses_text() {
    let mut s = session();
    let image = png();
    let asset = import_media(&mut s, &Incoming { name: "photo.png", bytes: &image }).unwrap();
    assert_eq!((asset.mime.essence(), asset.meta.width, asset.meta.height), ("image/png", Some(3), Some(2)));
    s.validate_asset(&asset).unwrap();
    assert!(s.document().canvases().get(&C).unwrap().nodes().is_empty(), "it adds no node");
    let text = import_media(&mut s, &Incoming { name: "notes.txt", bytes: b"A forest at dawn" }).unwrap_err();
    assert!(text.message.contains("notes.txt") && text.message.contains("text"), "{}", text.message);
    assert_eq!(import_media(&mut s, &Incoming { name: "empty", bytes: b"" }).unwrap_err().kind, nodecraft_types::ErrorKind::InvalidInput);
}

#[test]
fn models_become_3d_nodes_and_unreadable_ones_are_refused_with_a_reason() {
    let mut s = session();
    let obj = b"v 0 0 0\nv 1 0 0\nv 0 1 0\nv 1 1 0\nf 1 2 4 3\n".to_vec();
    let mesh = nodecraft_media::decode_mesh(&obj, &MeshLimits::default()).unwrap();
    let glb = nodecraft_media::encode_glb(&mesh).unwrap();
    let external = br#"{"asset":{"version":"2.0"},"buffers":[{"byteLength":36,"uri":"model.bin"}],"bufferViews":[{"buffer":0,"byteLength":36}],"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],"nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}]}"#;
    let files = [Incoming { name: "quad.obj", bytes: &obj }, Incoming { name: "quad.glb", bytes: &glb }, Incoming { name: "split.gltf", bytes: external }];
    let imported = import_files(&mut s, C, AT, 300.0, &files, &ids(3)).unwrap();
    assert_eq!(imported.nodes, ids(2));
    for (id, mime) in ids(2).into_iter().zip(["model/obj", "model/gltf-binary"]) {
        let model = node(&s, id);
        assert_eq!(model.kind, "source.mesh");
        let Some(Value::Media(asset)) = model.params.get("asset") else { panic!("an asset parameter") };
        assert_eq!((asset.mime.essence(), asset.meta.vertices, asset.meta.triangles), (mime, Some(4), Some(2)));
    }
    let [(name, why)] = imported.skipped.as_slice() else { panic!("one skipped: {:?}", imported.skipped) };
    assert_eq!(name, "split.gltf");
    assert!(why.contains("3D model can't be read") && why.contains(".glb"), "{why}");
}

#[test]
fn pdfs_become_document_nodes_with_their_page_count_and_damaged_ones_are_refused() {
    let mut s = session();
    let pdf = nodecraft_media::pdf_fixture::pdf(&["", "", ""]);
    let damaged = b"%PDF-1.7\nnot really".to_vec();
    let empty = nodecraft_media::pdf_fixture::pdf(&[]);
    let files = [Incoming { name: "paper.pdf", bytes: &pdf }, Incoming { name: "damaged.pdf", bytes: &damaged }, Incoming { name: "empty.pdf", bytes: &empty }];
    let imported = import_files(&mut s, C, AT, 300.0, &files, &ids(3)).unwrap();
    assert_eq!(imported.nodes, ids(1));
    let document = node(&s, ids(1)[0]);
    assert_eq!(document.kind, nodecraft_nodes::document::SOURCE);
    let Some(Value::Media(asset)) = document.params.get("asset") else { panic!("an asset parameter") };
    assert_eq!((asset.mime.essence(), asset.meta.page_count), ("application/pdf", Some(3)));
    let [(name, why), (empty_name, empty_why)] = imported.skipped.as_slice() else { panic!("two skipped: {:?}", imported.skipped) };
    assert_eq!(name, "damaged.pdf");
    assert!(why.contains("PDF can't be read"), "{why}");
    assert_eq!((empty_name.as_str(), empty_why.as_str()), ("empty.pdf", "the PDF has no pages"));
}

const WORKFLOW: &str =
    r#"{"1": {"class_type": "CLIPTextEncode", "inputs": {"text": "a red fox"}}, "2": {"class_type": "SaveImage", "inputs": {"images": ["1", 0]}}}"#;

fn read_comfy_nodes(s: &mut Session) {
    let info = br#"{"CLIPTextEncode": {"input": {"required": {"text": ["STRING", {"multiline": true}]}}, "output": ["IMAGE"]},
        "SaveImage": {"input": {"required": {"images": ["IMAGE", {}]}}, "output": [], "output_node": true}}"#;
    let catalog = nodecraft_comfy::NodeCatalog::parse(info).unwrap().0;
    crate::comfy_workflow_cmds::finish(s, 1, Ok(std::sync::Arc::new(catalog).into()));
}

#[test]
fn a_dropped_comfyui_workflow_becomes_its_card_beside_other_files() {
    let mut s = session();
    read_comfy_nodes(&mut s);
    let image = png();
    let files = [Incoming { name: "fox.json", bytes: WORKFLOW.as_bytes() }, Incoming { name: "a.png", bytes: &image }];
    let imported = import_files(&mut s, C, AT, 300.0, &files, &ids(2)).unwrap();
    assert_eq!(imported.skipped, []);
    let card = node(&s, ids(1)[0]);
    assert_eq!(card.kind, nodecraft_nodes::comfy_workflow::ID);
    assert_eq!(card.title, "fox");
    assert_eq!((card.pos.x, card.pos.y), (AT.x, AT.y));
    assert!(nodecraft_nodes::comfy_workflow::card(card).unwrap().mapping.params.iter().any(|p| p.input == "text"), "the prompt is a parameter");
    assert_eq!(node(&s, ids(2)[1]).kind, "source.image");
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert!(s.document().canvases().get(&C).unwrap().nodes().is_empty(), "one undo step");
}

#[test]
fn a_dropped_workflow_waits_for_the_servers_nodes_and_other_json_stays_text() {
    let mut s = session();
    let other = br#"{"prompt": "a red fox", "seed": 7}"#;
    let files = [Incoming { name: "fox.json", bytes: WORKFLOW.as_bytes() }, Incoming { name: "notes.json", bytes: other }];
    let imported = import_files(&mut s, C, AT, 300.0, &files, &ids(2)).unwrap();
    assert_eq!(imported.skipped.len(), 1);
    assert_eq!(imported.skipped[0].0, "fox.json");
    assert!(imported.skipped[0].1.contains("Read ComfyUI server nodes"), "{:?}", imported.skipped);
    assert_eq!(node(&s, ids(2)[1]).kind, "source.text");

    read_comfy_nodes(&mut s);
    let missing = WORKFLOW.replace("SaveImage", "FancySave");
    let imported = import_files(&mut s, C, AT, 300.0, &[Incoming { name: "fancy.json", bytes: missing.as_bytes() }], &[NodeId::from_bytes([9; 16])]).unwrap();
    assert!(imported.skipped[0].1.contains("FancySave"), "{:?}", imported.skipped);
}

#[test]
fn only_workflow_shaped_json_is_taken_for_a_workflow() {
    use crate::comfy_workflow_cmds::is_workflow;
    assert!(is_workflow(WORKFLOW));
    assert!(is_workflow(r#"{"nodes": [], "links": [], "version": 0.4}"#));
    assert!(!is_workflow(r#"{"nodes": [{"id": "Myriel", "group": 1}], "links": [{"source": "Napoleon", "target": "Myriel"}]}"#), "a d3 graph");
    for text in ["", "[]", "{}", r#"{"1": {"inputs": {}}}"#, r#"{"1": {"class_type": 5}}"#, r#"{"nodes": []}"#, "a red fox"] {
        assert!(!is_workflow(text), "{text}");
    }
}

#[test]
fn a_workflow_card_too_large_for_the_drop_is_skipped_not_the_whole_drop() {
    let mut s = session();
    read_comfy_nodes(&mut s);
    // The card stores the long prompt in its workflow, its mapping and its values.
    let prompt = "fox ".repeat(60 * 1024);
    let workflow = WORKFLOW.replace("a red fox", &prompt);
    let notes = "n".repeat(MAX_DROP_TEXT_BYTES - workflow.len() - 1024);
    let files = [Incoming { name: "notes.txt", bytes: notes.as_bytes() }, Incoming { name: "fox.JSON", bytes: workflow.as_bytes() }];
    let imported = import_files(&mut s, C, AT, 300.0, &files, &ids(2)).unwrap();
    assert_eq!(imported.skipped.len(), 1, "{:?}", imported.skipped);
    assert!(imported.skipped[0].1.contains("comfy.workflow.import"), "{:?}", imported.skipped);
    assert_eq!(node(&s, ids(1)[0]).kind, "source.text", "the rest of the drop lands");

    let mut s = session();
    read_comfy_nodes(&mut s);
    let small = [Incoming { name: "Fox.JSON", bytes: WORKFLOW.as_bytes() }];
    import_files(&mut s, C, AT, 300.0, &small, &ids(1)).unwrap();
    assert_eq!(node(&s, ids(1)[0]).title, "Fox");
}

#[test]
fn positioned_import_measures_complete_payloads_and_rejects_before_publication() {
    let mut s = session();
    let before = s.document().clone();
    let image = png();
    let files = [Incoming { name: "image.png", bytes: &image }];
    let position = |node: &Node, kinds: &nodecraft_nodes::Registry| {
        assert!(matches!(node.params.get("asset"), Some(Value::Media(_))));
        assert_eq!(kinds.get(&node.kind).unwrap().resolve_instance(node).unwrap().outputs, node.outputs);
        Position { x: node.pos.x - 160.0, y: node.pos.y - 143.5 }
    };
    import_files_positioned(&mut s, C, AT, 300.0, &files, &ids(1), &[], &position).unwrap();
    assert_eq!(node(&s, ids(1)[0]).pos, Position { x: AT.x - 160.0, y: AT.y - 143.5 });
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.document(), &before);
    // A separate empty session proves a rejected geometry plan cannot publish its candidate assets.
    let mut s = session();
    let bad = |_: &Node, _: &nodecraft_nodes::Registry| Position { x: f32::NAN, y: 0.0 };
    assert!(import_files_positioned(&mut s, C, AT, 300.0, &files, &ids(1), &[], &bad).is_err());
    assert_eq!(s.document(), &before);
    assert!(s.assets().is_empty());
    assert_eq!(s.revision(), 0);
    assert!(!s.can_undo());
}

/// A partial library import (#96): one outcome per file in order, duplicates and files the project
/// already holds add nothing, failures say why, and retrying only the failed ones finishes it.
#[test]
fn a_partial_library_import_reports_each_file_and_retries_only_the_failed_ones() {
    let mut s = session();
    let photo = png();
    let other = nodecraft_media::encode_png(2, 2, &[9; 16], &Limits::default()).unwrap();
    let broken = b"\x89PNG\r\n\x1a\nnot really a png".to_vec();
    let files = [
        Incoming { name: "/home/someone/private/holiday.png", bytes: &photo },
        Incoming { name: "notes.txt", bytes: b"Plain notes" },
        Incoming { name: "C:\\Users\\someone\\copy.png", bytes: &photo },
        Incoming { name: "/home/someone/broken.png", bytes: &broken },
        Incoming { name: "empty.bin", bytes: b"" },
        Incoming { name: "other.png", bytes: &other },
    ];
    let before = s.document().clone();
    let place = |node: &Node, _: &nodecraft_nodes::Registry| node.pos;
    let imported = import_library(&mut s, C, AT, 300.0, &files, &ids(6), &[], &place).unwrap();
    let states: Vec<&FileState> = imported.files.iter().map(|(_, state)| state).collect();
    let hash = nodecraft_types::Blake3::from_bytes(*blake3::hash(&photo).as_bytes());
    assert_eq!(states[0], &FileState::Added { node: ids(6)[0], hash });
    assert!(matches!(states[1], FileState::Failed { reason } if reason.contains("text")), "{states:?}");
    assert_eq!(states[2], &FileState::Duplicate { of: 0, hash }, "the same bytes again add nothing");
    assert!(matches!(states[3], FileState::Failed { reason } if reason.contains("image")), "{states:?}");
    assert!(matches!(states[4], FileState::Failed { reason } if reason.contains("empty")), "{states:?}");
    assert!(matches!(states[5], FileState::Added { .. }));
    assert_eq!(imported.failed(), [1, 3, 4]);
    assert_eq!(imported.summary(), "2 added · 1 duplicate · 3 failed");
    // Only the file's name is kept, never its folder.
    let names: Vec<&str> = imported.files.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["holiday.png", "notes.txt", "copy.png", "broken.png", "empty.bin", "other.png"]);
    assert_eq!(node(&s, ids(6)[0]).title, "holiday.png");
    assert!(imported.files.iter().all(|(_, state)| !matches!(state, FileState::Failed { reason } if reason.contains("someone"))), "no reason quotes a folder");
    let saved = serde_json::to_string(s.document()).unwrap();
    assert!(!saved.contains("someone") && !saved.contains("private"), "no private path in the document");
    // One undo step for the whole import.
    let after = s.document().clone();
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.document(), &before);
    s.dispatch("edit.redo", &json!({})).unwrap();
    assert_eq!(s.document(), &after);

    // Retry the failed ones with the broken file fixed: it imports, the photo is already held.
    let fixed = nodecraft_media::encode_png(1, 1, &[1; 4], &Limits::default()).unwrap();
    let retry = [Incoming { name: "broken.png", bytes: &fixed }, Incoming { name: "holiday.png", bytes: &photo }];
    let fresh: Vec<NodeId> = (20..22).map(|i| NodeId::from_bytes([i; 16])).collect();
    let again = import_library(&mut s, C, AT, 300.0, &retry, &fresh, &[], &place).unwrap();
    assert!(matches!(again.files[0].1, FileState::Added { node, .. } if node == fresh[0]));
    assert_eq!(again.files[1].1, FileState::InLibrary { hash }, "already in the library: no second copy, no card");
    assert!(again.failed().is_empty());
    assert_eq!(s.document().canvases()[&C].nodes().len(), 3);
}

#[test]
fn a_library_import_is_bounded_and_refuses_a_malformed_request() {
    let mut s = session();
    let photo = png();
    let place = |node: &Node, _: &nodecraft_nodes::Registry| node.pos;
    // More files than one import takes: the rest fail, to be imported next.
    let files: Vec<Incoming<'_>> = (0..MAX_FILES + 2).map(|_| Incoming { name: "same.png", bytes: &photo }).collect();
    let many: Vec<NodeId> = (0..MAX_FILES + 2).map(|i| NodeId::from_bytes([u8::try_from(i).unwrap().wrapping_add(1); 16])).collect();
    let imported = import_library(&mut s, C, AT, 300.0, &files, &many, &[], &place).unwrap();
    assert_eq!(imported.nodes().len(), 1, "identical bytes make one card");
    assert_eq!(imported.failed(), [MAX_FILES, MAX_FILES + 1]);
    // A file over the per-file cap fails without being hashed or stored.
    let huge = vec![0u8; MAX_ASSET_BYTES + 1];
    let one = import_library(&mut s, C, AT, 300.0, &[Incoming { name: "huge.png", bytes: &huge }], &ids(1), &[], &place).unwrap();
    assert!(matches!(&one.files[0].1, FileState::Failed { reason } if reason.contains("MiB")));
    assert_eq!(import_library(&mut s, C, AT, 300.0, &files, &[], &[], &place).unwrap_err().kind, nodecraft_types::ErrorKind::InvalidInput);
    let elsewhere = CanvasId::from_bytes([9; 16]);
    assert_eq!(import_library(&mut s, elsewhere, AT, 300.0, &files[..1], &ids(1), &[], &place).unwrap_err().kind, nodecraft_types::ErrorKind::NotFound);
    assert_eq!(public_name("a/b\\c\u{7}d.png"), "cd.png");
    assert_eq!(public_name("/"), "Imported file");
    assert_eq!(public_name(&"é".repeat(200)).chars().count(), MAX_NAME_CHARS);
}
