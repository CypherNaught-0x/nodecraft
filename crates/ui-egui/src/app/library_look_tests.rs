//! Pictures of what is kept to be used again: techniques, files, results, styles and Elements.
use super::*;
use crate::app::library_browsers::Tab;
use crate::app::library_browsers_tests::{add_style, with_paintings, with_photo};
use nodecraft_types::TechniqueId;

fn named(byte: u8) -> NodeId {
    NodeId::from_bytes([byte; 16])
}

/// Brings a control into view and clicks it.
fn click(h: &mut Shell, label: &str) {
    h.get_all_by_label(label).next().unwrap().scroll_to_me();
    h.run_steps(20);
    h.get_all_by_label(label).next().unwrap().click();
    h.run_steps(20);
}

fn show(h: &mut Shell, tab: Tab) {
    h.state_mut().library.open = true;
    h.state_mut().library.browsers.tab = tab;
    h.run_steps(20);
}

/// Two published versions, one of them kept, and two saved shaders.
fn with_techniques() -> NodeCraftApp {
    let mut app = plain();
    let canvas = app.canvas;
    let text = app.session.document().canvases().get(&canvas).unwrap().nodes().values().find(|n| n.kind == "source.text").unwrap().id;
    let versions = [("Harbour at dawn", "Turns a line about a place into a wide view of it, with the light of early morning"), ("Echo", "")];
    for (n, (name, description)) in (0x71u8..).zip(versions) {
        let published = CanvasId::from_bytes([n; 16]);
        let params = json!({"canvas": canvas, "published": published, "seed": named(n), "technique": TechniqueId::from_bytes([n; 16]),
            "name": name, "description": description, "outputs": [{"node": text, "name": "Text"}]});
        app.session.dispatch("technique.publish", &params).unwrap();
    }
    app.session.dispatch("library.add", &json!({"canvas": CanvasId::from_bytes([0x71; 16])})).unwrap();
    let card = named(0x5a);
    app.session.dispatch("node.create", &json!({"canvas": canvas, "id": card, "kind": nodecraft_nodes::shader::ID, "pos": {"x": 900, "y": 900}})).unwrap();
    for name in ["Glow", "Film grain"] {
        app.session.dispatch("shader.save", &json!({"canvas": canvas, "id": card, "name": name})).unwrap();
    }
    app
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_techniques() {
    at_every_size("techniques", with_techniques, (Role::Button, "Keep"), |h| {
        show(h, Tab::Library);
        click(h, "Remove");
    });
    for_both("templates", WINDOW, plain, (Role::Button, "Add template"), |h| {
        show(h, Tab::Library);
        h.get_all_by_label("Add template").next().unwrap().scroll_to_me();
        h.run_steps(30);
    });
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_browsers() {
    let made = |h: &mut Shell| {
        with_photo(h);
        with_paintings(h);
    };
    let seen = |h: &mut Shell| {
        for _ in 0..20 {
            h.run_steps(2);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    at_every_size("assets", plain, (Role::Button, "Insert"), |h| {
        made(h);
        show(h, Tab::Assets);
        click(h, "Holiday photo");
        seen(h);
    });
    for_both("assets-address", WINDOW, plain, (Role::Button, "Dismiss"), |h| {
        made(h);
        let line = |name: &str, state: &str, failed| crate::app::library_browsers::ImportLine { name: name.into(), state: state.into(), failed };
        let browsers = &mut h.state_mut().library.browsers;
        browsers.url = Some("https://192.168.1.20/photo.png".into());
        browsers.report = Some(crate::app::library_browsers::ImportReport {
            summary: "1 added · 1 failed".into(),
            lines: vec![line("beach.png", "added", false), line("notes.txt", "text isn't kept in the library", true)],
            retry: vec!["notes.txt".into()],
        });
        show(h, Tab::Assets);
        seen(h);
    });
    at_every_size("results", plain, (Role::Button, "Use this result"), |h| {
        made(h);
        show(h, Tab::History);
        click(h, "Painter · 1/2");
        seen(h);
    });
    for_both("my-library", WINDOW, plain, (Role::Button, "Remove from My library"), |h| {
        made(h);
        show(h, Tab::Assets);
        click(h, "Holiday photo");
        click(h, "More for the ticked");
        click(h, "Save to My library");
        click(h, "My library");
        seen(h);
    });
    at_every_size("styles", plain, (Role::Button, "Use on selected card"), |h| {
        add_style(h, named(70), "Ink wash", "fal", "flux-1", "inkwash");
        add_style(h, named(72), "Mara", "higgsfield", "soul-2", "mara");
        show(h, Tab::Styles);
    });
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_elements() {
    let filled = || {
        use nodecraft_engine::element_library::{ElementStore, MemoryElements, install};
        let mut app = plain();
        let store = std::rc::Rc::new(MemoryElements::default());
        install(&mut app.session, store.clone());
        let png = nodecraft_media::encode_png(8, 6, &[120; 8 * 6 * 4], &Default::default()).unwrap();
        let (canvas, at) = (app.canvas, nodecraft_graph::Position { x: 1400.0, y: 900.0 });
        let picture = nodecraft_engine::import::Incoming { name: "pic.png", bytes: &png };
        nodecraft_engine::import::import_files(&mut app.session, canvas, at, 300.0, &[picture], &[named(40)]).unwrap();
        app.selection.only(named(40));
        app.make_element();
        let card = app.session.document().canvases()[&canvas].nodes().values().find(|n| n.kind == nodecraft_nodes::element::ID).unwrap().id;
        for name in ["Harbourmaster", "Mara"] {
            app.session.dispatch("element.save", &json!({"canvas": canvas, "id": card})).unwrap();
            app.session.dispatch("library.rename_element", &json!({"name": "element", "to": name})).unwrap();
        }
        app.session.dispatch("library.share_element", &json!({"name": "Mara", "shared": true})).unwrap();
        // A newer build's entry, put in the library file by hand.
        let mut kept: serde_json::Value = serde_json::from_slice(&store.load().unwrap().unwrap()).unwrap();
        let odd = json!({"name": "Villain", "category": "character", "guidelines": "", "images": [], "shared": false, "voice": "low"});
        kept["elements"].as_array_mut().unwrap().push(odd);
        store.save(&serde_json::to_vec(&kept).unwrap()).unwrap();
        app
    };
    at_every_size("elements", filled, (Role::Button, "Place"), |h| {
        h.state_mut().element_library.open = true;
        h.run_steps(20);
    });
    for_both("elements-menu", WINDOW, filled, (Role::Button, "Rename"), |h| {
        h.state_mut().element_library.open = true;
        h.run_steps(20);
        click(h, "More for Mara");
        h.run_steps(20);
    });
}
