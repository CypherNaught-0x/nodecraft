//! What a bypassed card looks like, read from the rendered picture.
use super::*;
use crate::theme::ThemeKind;
use egui::accesskit::Role;
use egui_kittest::{
    Harness,
    kittest::{NodeT as _, Queryable},
};

const ON: NodeId = NodeId::from_bytes([1; 16]);
const OFF: NodeId = NodeId::from_bytes([2; 16]);
const WORDS: NodeId = NodeId::from_bytes([3; 16]);
const PAN: Vec2 = Vec2::new(40.0, 60.0);

struct Scene {
    kinds: nodecraft_nodes::Registry,
    /// The card, whether it is bypassed, and what is typed on it.
    cards: Vec<(Node, bool, EditorState)>,
    picture: Option<egui::TextureHandle>,
}

/// The same action twice, working and bypassed, and a bypassed card that writes.
fn scene(kind: ThemeKind, zoom: f32) -> Harness<'static, Scene> {
    let (kinds, _) = nodecraft_engine::generation_catalog::default_registry().unwrap();
    let text = |words: &str| Value::Text(words.into());
    let cards = [
        (ON, "image.grade", "Colour grade", 0.0, false, vec![]),
        (OFF, "image.grade", "Colour grade", 380.0, true, vec![]),
        (WORDS, "generation.text", "Narration", 760.0, true, vec![("prompt", text("The desert keeps its own time."))]),
    ]
    .map(|(id, kind, title, x, bypassed, params)| {
        let values = params.into_iter().map(|(name, value)| (name.into(), value)).collect();
        let mut node = kinds.get(kind).unwrap().instantiate_instance(id, Default::default(), &values).unwrap();
        node.title = title.into();
        node.pos = Position { x, y: 0.0 };
        (node, bypassed, EditorState::default())
    });
    let mut h = Harness::builder().with_max_steps(60).with_size(Vec2::new(1200.0, 700.0)).with_pixels_per_point(2.0).wgpu().build_ui_state(
        move |ui, scene: &mut Scene| {
            crate::theme::apply(ui.ctx(), kind);
            let t = kind.tokens();
            let view = CanvasView { zoom, pan: PAN };
            let screen = ui.ctx().content_rect();
            ui.painter().rect_filled(screen, 0.0, t.canvas_bg);
            crate::canvas::paint_grid(ui.painter(), screen, &view, t);
            let picture = scene.picture.get_or_insert_with(|| {
                ui.ctx().load_texture("picture", egui::ColorImage::filled([16, 9], egui::Color32::from_rgb(200, 90, 60)), egui::TextureOptions::LINEAR)
            });
            let picture = crate::preview::Preview::Ready {
                texture: picture.id(),
                size: [1600, 900],
                source_size: [1600, 900],
                mean: egui::Color32::GRAY,
                developed: 1.0,
            };
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(screen));
            for (node, bypassed, editor) in &mut scene.cards {
                let descriptor = scene.kinds.get(&node.kind).unwrap().descriptor();
                let visible = descriptor.params.params.iter().map(|spec| spec.name.clone()).collect::<BTreeSet<_>>();
                let card = CardView {
                    descriptor: Some(descriptor),
                    inputs: &descriptor.inputs,
                    visible: Some(&visible),
                    enabled: Some(&visible),
                    preview_pos: None,
                    images: if node.id == WORDS { (vec![], 0) } else { (vec![vec![picture]], 1) },
                    grid: None,
                    roles: None,
                    listed: None,
                    lists: None,
                    prompt_wired: None,
                    elements: &BTreeMap::new(),
                    mentions: &[],
                    mention_blocked: None,
                    partial: None,
                    connected: (Vec::new(), 0),
                    local_text: None,
                    video: None,
                    audio: None,
                    mesh: None,
                    outdated: None,
                    bypassed: *bypassed,
                    prompt_overlay: true,
                    variations: Default::default(),
                    export_folder: None,
                    include_recipe: false,
                    links: None,
                    wired: &[],
                    model: None,
                    price: crate::controls::Price::Pending,
                    listed_price: None,
                    last_cost: None,
                    status: &states::IDLE,
                    sketch: None,
                    mode: None,
                };
                show(&mut ui, &view, node, card, editor, false, t);
            }
        },
        Scene { kinds, cards: cards.into(), picture: None },
    );
    h.run();
    h
}

/// The part of the screen a card takes.
fn body(h: &Harness<'_, Scene>, id: NodeId, zoom: f32, t: &Tokens) -> Rect {
    let (node, ..) = h.state().cards.iter().find(|(node, ..)| node.id == id).unwrap();
    let descriptor = h.state().kinds.get(&node.kind).unwrap().descriptor();
    CanvasView { zoom, pan: PAN }.rect_to_screen(Pos2::ZERO, world_rect(node, Some(descriptor), t))
}

#[test]
fn only_a_bypassed_card_is_see_through() {
    for kind in [ThemeKind::Dark, ThemeKind::Light] {
        let t = kind.tokens();
        for zoom in [1.0, 0.7, 0.4] {
            let mut h = scene(kind, zoom);
            let image = h.render().unwrap();
            let at = |pos: Pos2| {
                let [r, g, b, _] = image.get_pixel((pos.x * 2.0) as u32, (pos.y * 2.0) as u32).0;
                egui::Color32::from_rgb(r, g, b)
            };
            // In the margin between the outline and what the card holds, over a dozen places so that
            // dots of the grid don't matter.
            let margin = |id| {
                let body = body(&h, id, zoom, t);
                // Of a poster, the part above the shade its name stands on.
                let (from, to) = if zoom >= BODY_MIN_ZOOM { (80.0 * zoom, body.height() - 20.0 * zoom) } else { (20.0 * zoom, 90.0 * zoom) };
                let (from, to) = (body.top() + from, body.top() + to);
                (0..12).map(|i| at(Pos2::new(body.left() + 5.0 * zoom, from + (to - from) * i as f32 / 11.0))).collect::<Vec<_>>()
            };
            let count = |id, color| margin(id).into_iter().filter(|seen| *seen == color).count();
            if zoom >= BODY_MIN_ZOOM {
                assert_eq!(count(ON, t.card_fill), 12, "{kind:?} at {zoom}: a card is solid");
            } else {
                // Its picture is all over it, and faint when bypassed.
                assert_eq!(count(ON, egui::Color32::from_rgb(200, 90, 60)), 12, "{kind:?} at {zoom}: {:?}", margin(ON));
                let faint = t.canvas_bg.lerp_to_gamma(egui::Color32::from_rgb(200, 90, 60), t.bypass_picture);
                let near = |seen: &egui::Color32| seen.to_array().iter().zip(faint.to_array()).all(|(a, b)| a.abs_diff(b) <= 3);
                assert!(margin(OFF).iter().filter(|seen| near(seen)).count() >= 9, "{kind:?} at {zoom}: the canvas shows through: {:?}", margin(OFF));
            }
            for id in [OFF, WORDS].into_iter().filter(|id| zoom >= BODY_MIN_ZOOM || *id == WORDS) {
                assert!(count(id, t.canvas_bg) >= 9, "{kind:?} at {zoom}: the canvas shows through: {:?}", margin(id));
            }

            // Down its left edge the outline comes and goes.
            let edge = body(&h, WORDS, zoom, t);
            let line: Vec<bool> = (0..(120.0 * zoom) as u32 * 2)
                .map(|i| at(Pos2::new(edge.left() + 0.6 * zoom, edge.top() + 40.0 * zoom + i as f32 / 2.0)) != t.canvas_bg)
                .collect();
            let changes = line.windows(2).filter(|pair| pair[0] != pair[1]).count();
            assert!(changes >= 12, "{kind:?} at {zoom}: {changes} ends of dashes");
        }
    }
}

#[test]
fn a_bypassed_card_says_so_and_still_works() {
    let h = scene(ThemeKind::Dark, 1.0);
    assert!(h.query_by_role_and_label(Role::Button, "Rename Colour grade, bypassed").is_some());
    assert_eq!(h.query_all_by_role_and_label(Role::Button, "Rename Colour grade").count(), 1, "the other one isn't");
    // Its settings can still be set.
    assert_eq!(h.query_all_by_role_and_label(Role::Slider, "Contrast").filter(|slider| !slider.accesskit_node().is_disabled()).count(), 2);
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_a_bypassed_card() {
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS") else { return };
    for (kind, theme) in [(ThemeKind::Dark, "dark"), (ThemeKind::Light, "light")] {
        for zoom in [1.0, 0.4] {
            let mut h = scene(kind, zoom);
            h.render().unwrap().save(std::path::Path::new(&folder).join(format!("bypassed-{:.0}-{theme}.png", zoom * 100.0))).unwrap();
        }
    }
}
