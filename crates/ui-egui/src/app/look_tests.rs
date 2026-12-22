//! Pictures of the interface with its real theme, for a person to look at beside the design:
//! `NODECRAFT_SHOTS=/abs/folder cargo xtask … nextest run --run-ignored only -E 'test(pictures_)'`.
//! What they must show is checked by the other tests; these only draw.
use super::super::tests::bulk71_app;
use super::super::topbar_tests::reveal;
use super::*;
use egui_kittest::{Harness, kittest::Queryable};

type Shell = Harness<'static, NodeCraftApp>;

fn shell(app: NodeCraftApp, size: Vec2, kind: ThemeKind) -> Shell {
    let mut app = app;
    app.theme = kind;
    let mut h = Harness::builder()
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(120)
        .with_size(size)
        .with_pixels_per_point(2.0)
        .wgpu()
        .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run_steps(8);
    h
}

fn save(h: &mut Shell, name: &str) {
    let Some(dir) = std::env::var_os("NODECRAFT_SHOTS") else { return };
    h.render().unwrap().save(std::path::Path::new(&dir).join(format!("{name}.png"))).unwrap();
}

fn press(h: &mut Shell, label: &str) {
    reveal(h, label);
    h.get_all_by_label(label).next().unwrap().click();
    h.run_steps(8);
}

fn secondary(h: &mut Shell, pos: Pos2) {
    h.hover_at(pos);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(2);
    }
    h.run_steps(20);
}

fn for_both(name: &str, size: Vec2, app: impl Fn() -> NodeCraftApp, scene: impl Fn(&mut Shell)) {
    for (kind, theme) in [(ThemeKind::Dark, "dark"), (ThemeKind::Light, "light")] {
        let mut h = shell(app(), size, kind);
        scene(&mut h);
        save(&mut h, &format!("{name}-{theme}"));
    }
}

const WINDOW: Vec2 = Vec2::new(1000.0, 700.0);
const SMALL: Vec2 = Vec2::new(640.0, 400.0);

fn plain() -> NodeCraftApp {
    NodeCraftApp::headless().unwrap()
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_panels() {
    for (size, at) in [(WINDOW, ""), (SMALL, "small-")] {
        for panel in ["API keys", "Budgets", "Techniques", "Sheets", "Queue", "Comments", "File"] {
            let name = format!("{at}{}", panel.to_lowercase().replace(' ', "-"));
            for_both(&name, size, plain, |h| press(h, panel));
        }
    }
    for_both("shortcuts", WINDOW, plain, |h| {
        h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Questionmark);
        h.run_steps(8);
    });
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_canvas() {
    for_both("canvas", Vec2::new(1400.0, 900.0), plain, |_| {});
    for_both("shared-parameters", Vec2::new(1200.0, 800.0), bulk71_app, |_| {});
    for_both("card-menu", WINDOW, plain, |h| {
        let app = h.state();
        let node = app.session.document().canvases().get(&app.canvas).unwrap().nodes().values().next().unwrap().id;
        let at = app.view.rect_to_screen(app.viewport.min, app.navigation.geometry.rects[&node]).min + Vec2::splat(8.0);
        secondary(h, at);
    });
    for_both("palette", WINDOW, plain, |h| {
        let viewport = h.state().viewport;
        h.state_mut().open_palette_in_middle(viewport);
        h.run_steps(20);
    });
}
