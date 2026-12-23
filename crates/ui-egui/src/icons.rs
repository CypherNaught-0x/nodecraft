//! NodeCraft's finite icon catalog (#955): Tabler outline icons (assets and license:
//! `assets/icons/tabler`) and our own in the same 24-point grid and stroke (`assets/icons/nodecraft`).
//! Craft prepares embedded SVGs once; egui's SVG loader rasterizes at the requested pixel size.
//! The white intermediate is an alpha mask. Visible colours always come from theme tokens.
use crate::theme::{self, Tokens};
use craft_ui::icons::{SvgIconSet, SvgStyle};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Search,
    Comments,
    Key,
    Wallet,
    Chart,
    Open,
    Save,
    Table,
    Technique,
    Elements,
    Queue,
    Share,
    Server,
    Plugin,
    More,
    Apps,
    Cloud,
    Plug,
    Info,
    Success,
    Warning,
    Error,
    Close,
    File,
    Tag,
    Plus,
    Minus,
    Check,
    Down,
    Up,
    Left,
    Right,
    Run,
    Bypass,
    Play,
    Pause,
    Stop,
    Retry,
    Clock,
    History,
    Expand,
    Download,
    Publish,
    Copy,
    Ratio,
    Sliders,
    Wand,
    Map,
    Fit,
    Tidy,
    Trash,
    Lock,
    Keyboard,
    Sun,
    Text,
    Image,
    Video,
    Audio,
    Mesh,
    Document,
    Style,
    Agent,
    Dock,
    FitSelected,
    Canvas,
}

const ASSETS: &[(&str, &[u8])] = &[
    ("table", include_bytes!("../../../assets/icons/tabler/table.svg")),
    ("affiliate", include_bytes!("../../../assets/icons/tabler/affiliate.svg")),
    ("components", include_bytes!("../../../assets/icons/tabler/components.svg")),
    ("list-details", include_bytes!("../../../assets/icons/tabler/list-details.svg")),
    ("share", include_bytes!("../../../assets/icons/tabler/share.svg")),
    ("server", include_bytes!("../../../assets/icons/tabler/server.svg")),
    ("puzzle", include_bytes!("../../../assets/icons/tabler/puzzle.svg")),
    ("dots", include_bytes!("../../../assets/icons/tabler/dots.svg")),
    ("apps", include_bytes!("../../../assets/icons/tabler/apps.svg")),
    ("cloud", include_bytes!("../../../assets/icons/tabler/cloud.svg")),
    ("search", include_bytes!("../../../assets/icons/tabler/search.svg")),
    ("message-circle", include_bytes!("../../../assets/icons/tabler/message-circle.svg")),
    ("key", include_bytes!("../../../assets/icons/tabler/key.svg")),
    ("wallet", include_bytes!("../../../assets/icons/tabler/wallet.svg")),
    ("folder-open", include_bytes!("../../../assets/icons/tabler/folder-open.svg")),
    ("device-floppy", include_bytes!("../../../assets/icons/tabler/device-floppy.svg")),
    ("plug-connected", include_bytes!("../../../assets/icons/tabler/plug-connected.svg")),
    ("info-circle", include_bytes!("../../../assets/icons/tabler/info-circle.svg")),
    ("circle-check", include_bytes!("../../../assets/icons/tabler/circle-check.svg")),
    ("alert-triangle", include_bytes!("../../../assets/icons/tabler/alert-triangle.svg")),
    ("alert-circle", include_bytes!("../../../assets/icons/tabler/alert-circle.svg")),
    ("x", include_bytes!("../../../assets/icons/tabler/x.svg")),
    ("file", include_bytes!("../../../assets/icons/tabler/file.svg")),
    ("tag", include_bytes!("../../../assets/icons/tabler/tag.svg")),
    ("nodecraft-plus", include_bytes!("../../../assets/icons/nodecraft/plus.svg")),
    ("nodecraft-minus", include_bytes!("../../../assets/icons/nodecraft/minus.svg")),
    ("nodecraft-check", include_bytes!("../../../assets/icons/nodecraft/check.svg")),
    ("nodecraft-chevron-down", include_bytes!("../../../assets/icons/nodecraft/chevron-down.svg")),
    ("nodecraft-chevron-up", include_bytes!("../../../assets/icons/nodecraft/chevron-up.svg")),
    ("nodecraft-chevron-left", include_bytes!("../../../assets/icons/nodecraft/chevron-left.svg")),
    ("nodecraft-chevron-right", include_bytes!("../../../assets/icons/nodecraft/chevron-right.svg")),
    ("nodecraft-arrow-up", include_bytes!("../../../assets/icons/nodecraft/arrow-up.svg")),
    ("nodecraft-bypass", include_bytes!("../../../assets/icons/nodecraft/bypass.svg")),
    ("nodecraft-play", include_bytes!("../../../assets/icons/nodecraft/play.svg")),
    ("nodecraft-pause", include_bytes!("../../../assets/icons/nodecraft/pause.svg")),
    ("nodecraft-stop", include_bytes!("../../../assets/icons/nodecraft/stop.svg")),
    ("nodecraft-retry", include_bytes!("../../../assets/icons/nodecraft/retry.svg")),
    ("nodecraft-clock", include_bytes!("../../../assets/icons/nodecraft/clock.svg")),
    ("nodecraft-history", include_bytes!("../../../assets/icons/nodecraft/history.svg")),
    ("nodecraft-expand", include_bytes!("../../../assets/icons/nodecraft/expand.svg")),
    ("nodecraft-publish", include_bytes!("../../../assets/icons/nodecraft/publish.svg")),
    ("nodecraft-download", include_bytes!("../../../assets/icons/nodecraft/download.svg")),
    ("nodecraft-copy", include_bytes!("../../../assets/icons/nodecraft/copy.svg")),
    ("nodecraft-ratio", include_bytes!("../../../assets/icons/nodecraft/ratio.svg")),
    ("nodecraft-sliders", include_bytes!("../../../assets/icons/nodecraft/sliders.svg")),
    ("nodecraft-wand", include_bytes!("../../../assets/icons/nodecraft/wand.svg")),
    ("nodecraft-canvas", include_bytes!("../../../assets/icons/nodecraft/canvas.svg")),
    ("nodecraft-map", include_bytes!("../../../assets/icons/nodecraft/map.svg")),
    ("nodecraft-fit", include_bytes!("../../../assets/icons/nodecraft/fit.svg")),
    ("nodecraft-tidy", include_bytes!("../../../assets/icons/nodecraft/tidy.svg")),
    ("nodecraft-trash", include_bytes!("../../../assets/icons/nodecraft/trash.svg")),
    ("nodecraft-lock", include_bytes!("../../../assets/icons/nodecraft/lock.svg")),
    ("nodecraft-keyboard", include_bytes!("../../../assets/icons/nodecraft/keyboard.svg")),
    ("nodecraft-sun", include_bytes!("../../../assets/icons/nodecraft/sun.svg")),
    ("nodecraft-text", include_bytes!("../../../assets/icons/nodecraft/text.svg")),
    ("nodecraft-image", include_bytes!("../../../assets/icons/nodecraft/image.svg")),
    ("nodecraft-video", include_bytes!("../../../assets/icons/nodecraft/video.svg")),
    ("nodecraft-audio", include_bytes!("../../../assets/icons/nodecraft/audio.svg")),
    ("nodecraft-mesh", include_bytes!("../../../assets/icons/nodecraft/mesh.svg")),
    ("nodecraft-document", include_bytes!("../../../assets/icons/nodecraft/document.svg")),
    ("nodecraft-style", include_bytes!("../../../assets/icons/nodecraft/style.svg")),
    ("nodecraft-agent", include_bytes!("../../../assets/icons/nodecraft/agent.svg")),
    ("nodecraft-dock", include_bytes!("../../../assets/icons/nodecraft/dock.svg")),
    ("nodecraft-fit-selected", include_bytes!("../../../assets/icons/nodecraft/fit-selected.svg")),
    ("nodecraft-chart", include_bytes!("../../../assets/icons/nodecraft/chart.svg")),
];

fn catalog() -> &'static SvgIconSet {
    static SET: OnceLock<SvgIconSet> = OnceLock::new();
    SET.get_or_init(|| {
        SvgIconSet::new(
            ASSETS,
            // Both palettes share the stroke. Only the draw-time colour varies by theme/state.
            SvgStyle { current_color: "white", stroke_width: Some(theme::DARK.icon_stroke) },
            "bytes://nodecraft/control-icons/v1/",
            "search",
        )
    })
}

impl Icon {
    pub const ALL: [Self; 65] = [
        Self::Search,
        Self::Comments,
        Self::Key,
        Self::Wallet,
        Self::Chart,
        Self::Open,
        Self::Save,
        Self::Table,
        Self::Technique,
        Self::Elements,
        Self::Queue,
        Self::Share,
        Self::Server,
        Self::Plugin,
        Self::More,
        Self::Apps,
        Self::Cloud,
        Self::Plug,
        Self::Info,
        Self::Success,
        Self::Warning,
        Self::Error,
        Self::Close,
        Self::File,
        Self::Tag,
        Self::Plus,
        Self::Minus,
        Self::Check,
        Self::Down,
        Self::Up,
        Self::Left,
        Self::Right,
        Self::Run,
        Self::Bypass,
        Self::Play,
        Self::Pause,
        Self::Stop,
        Self::Retry,
        Self::Clock,
        Self::History,
        Self::Expand,
        Self::Download,
        Self::Publish,
        Self::Copy,
        Self::Ratio,
        Self::Sliders,
        Self::Wand,
        Self::Map,
        Self::Fit,
        Self::Tidy,
        Self::Trash,
        Self::Lock,
        Self::Keyboard,
        Self::Sun,
        Self::Text,
        Self::Image,
        Self::Video,
        Self::Audio,
        Self::Mesh,
        Self::Document,
        Self::Style,
        Self::Agent,
        Self::Dock,
        Self::FitSelected,
        Self::Canvas,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Search => "search",
            Self::Comments => "message-circle",
            Self::Key => "key",
            Self::Wallet => "wallet",
            Self::Chart => "nodecraft-chart",
            Self::Open => "folder-open",
            Self::Save => "device-floppy",
            Self::Table => "table",
            Self::Technique => "affiliate",
            Self::Elements => "components",
            Self::Queue => "list-details",
            Self::Share => "share",
            Self::Server => "server",
            Self::Plugin => "puzzle",
            Self::More => "dots",
            Self::Apps => "apps",
            Self::Cloud => "cloud",
            Self::Plug => "plug-connected",
            Self::Info => "info-circle",
            Self::Success => "circle-check",
            Self::Warning => "alert-triangle",
            Self::Error => "alert-circle",
            Self::Close => "x",
            Self::File => "file",
            Self::Tag => "tag",
            Self::Plus => "nodecraft-plus",
            Self::Minus => "nodecraft-minus",
            Self::Check => "nodecraft-check",
            Self::Down => "nodecraft-chevron-down",
            Self::Up => "nodecraft-chevron-up",
            Self::Left => "nodecraft-chevron-left",
            Self::Right => "nodecraft-chevron-right",
            Self::Run => "nodecraft-arrow-up",
            Self::Bypass => "nodecraft-bypass",
            Self::Play => "nodecraft-play",
            Self::Pause => "nodecraft-pause",
            Self::Stop => "nodecraft-stop",
            Self::Retry => "nodecraft-retry",
            Self::Clock => "nodecraft-clock",
            Self::History => "nodecraft-history",
            Self::Expand => "nodecraft-expand",
            Self::Download => "nodecraft-download",
            Self::Publish => "nodecraft-publish",
            Self::Copy => "nodecraft-copy",
            Self::Ratio => "nodecraft-ratio",
            Self::Sliders => "nodecraft-sliders",
            Self::Wand => "nodecraft-wand",
            Self::Map => "nodecraft-map",
            Self::Fit => "nodecraft-fit",
            Self::Tidy => "nodecraft-tidy",
            Self::Trash => "nodecraft-trash",
            Self::Lock => "nodecraft-lock",
            Self::Keyboard => "nodecraft-keyboard",
            Self::Sun => "nodecraft-sun",
            Self::Text => "nodecraft-text",
            Self::Image => "nodecraft-image",
            Self::Video => "nodecraft-video",
            Self::Audio => "nodecraft-audio",
            Self::Mesh => "nodecraft-mesh",
            Self::Document => "nodecraft-document",
            Self::Style => "nodecraft-style",
            Self::Agent => "nodecraft-agent",
            Self::Dock => "nodecraft-dock",
            Self::FitSelected => "nodecraft-fit-selected",
            Self::Canvas => "nodecraft-canvas",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Search => "Search",
            Self::Comments => "Comments",
            Self::Key => "API keys",
            Self::Wallet => "Budgets",
            Self::Chart => "Spending",
            Self::Open => "Open",
            Self::Save => "Save",
            Self::Table => "Sheet",
            Self::Technique => "Techniques",
            Self::Elements => "Elements",
            Self::Queue => "Queue",
            Self::Share => "Share",
            Self::Server => "ComfyUI",
            Self::Plugin => "Plugins",
            Self::More => "More",
            Self::Apps => "Open as app",
            Self::Cloud => "Providers",
            Self::Plug => "Automation",
            Self::Info => "Information",
            Self::Success => "Success",
            Self::Warning => "Warning",
            Self::Error => "Error",
            Self::Close => "Dismiss",
            Self::File => "File",
            Self::Tag => "Tag filter",
            Self::Plus => "Add",
            Self::Minus => "Remove",
            Self::Check => "Chosen",
            Self::Down => "Open",
            Self::Up => "Close",
            Self::Left => "Previous",
            Self::Right => "Next",
            Self::Run => "Generate",
            Self::Bypass => "Bypass",
            Self::Play => "Play",
            Self::Pause => "Pause",
            Self::Stop => "Stop",
            Self::Retry => "Try again",
            Self::Clock => "Recent",
            Self::History => "Results",
            Self::Expand => "Expand",
            Self::Download => "Download",
            Self::Publish => "Publish",
            Self::Copy => "Duplicate",
            Self::Ratio => "Aspect ratio",
            Self::Sliders => "Settings",
            Self::Wand => "Improve prompt",
            Self::Map => "Map",
            Self::Fit => "Fit all",
            Self::Tidy => "Tidy up",
            Self::Trash => "Delete",
            Self::Lock => "Locked",
            Self::Keyboard => "Keyboard shortcuts",
            Self::Sun => "Appearance",
            Self::Text => "Text",
            Self::Image => "Image",
            Self::Video => "Video",
            Self::Audio => "Audio",
            Self::Mesh => "3D",
            Self::Document => "Document",
            Self::Style => "Style",
            Self::Agent => "Agent",
            Self::Dock => "Dock panel",
            Self::FitSelected => "Fit selected",
            Self::Canvas => "Canvases",
        }
    }

    /// Install only the SVG loader (idempotently), then use this icon at a token-sized extent.
    /// `size` is in screen points: egui requests a new SVG raster when DPI or UI zoom changes.
    pub fn image(self, ctx: &egui::Context, size: f32, t: &Tokens) -> egui::Image<'static> {
        egui_extras::install_image_loaders(ctx);
        egui::Image::new(catalog().source(self.name())).fit_to_exact_size(egui::Vec2::splat(size)).tint(t.text).alt_text(self.label())
    }

    /// The sign of a data type, the same on tiles, cards and in menus.
    pub fn of(modality: nodecraft_types::Modality) -> Self {
        use nodecraft_types::Modality;
        match modality {
            Modality::Text => Self::Text,
            Modality::Image => Self::Image,
            Modality::Video => Self::Video,
            Modality::Audio => Self::Audio,
            Modality::Mesh => Self::Mesh,
            Modality::Document => Self::Document,
            Modality::Style => Self::Style,
        }
    }

    /// Paints this icon into `rect` with `painter` (for a layer, such as the canvas's world space,
    /// that isn't a `Ui`), tinted `tint`. Nothing is painted until its texture has loaded.
    pub fn paint(self, ctx: &egui::Context, painter: &egui::Painter, rect: egui::Rect, tint: egui::Color32, t: &Tokens) {
        // A scaled layer (the zoomed canvas) shows the icon at its scale: raster it about that size.
        let scale = ctx.layer_transform_to_global(painter.layer_id()).map_or(1.0, |to_global| to_global.scaling);
        let scale = raster_scale(scale);
        let image = self.image(ctx, rect.height() * scale, t);
        match image.load_for_size(ctx, rect.size() * scale) {
            Ok(egui::load::TexturePoll::Ready { texture }) => {
                painter.image(texture.id, rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), tint);
            }
            // Still loading: look again next frame. A load error is not retried every frame.
            Ok(egui::load::TexturePoll::Pending { .. }) => ctx.request_repaint(),
            Err(_) => {}
        }
    }

    /// A labelled control keeps the same text/keyboard semantics as an ordinary egui button.
    pub fn button(self, ui: &egui::Ui, label: impl Into<egui::WidgetText>, t: &Tokens) -> egui::Button<'static> {
        egui::Button::image_and_text(self.image(ui.ctx(), t.icon_size, t), label)
    }

    /// Icon-only controls always expose an action label and tooltip, including when the caller
    /// supplies an empty label. Ordinary panels should prefer the labelled button above.
    pub fn icon_button(self, ui: &mut egui::Ui, label: &str, t: &Tokens) -> egui::Response {
        let label = if label.trim().is_empty() { self.label() } else { label };
        let response = ui.add(egui::Button::image(self.image(ui.ctx(), t.icon_size, t)));
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label));
        response.on_hover_text(label)
    }
}

/// The scale to raster an icon at that is shown at `scale`: the next one up in steps of √2, so that
/// zooming through the scales in between makes a handful of textures and not one for every frame.
fn raster_scale(scale: f32) -> f32 {
    if !scale.is_finite() || scale <= 0.0 {
        return 1.0;
    }
    ((scale.log2() * 2.0 - 0.001).ceil() / 2.0).exp2()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{
        Vec2,
        load::{ImagePoll, SizeHint},
    };
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn every_embedded_icon_renders_at_both_sizes_themes_and_pixel_densities() {
        for kind in [theme::ThemeKind::Dark, theme::ThemeKind::Light] {
            for density in [1.0, 2.0] {
                let t = kind.tokens();
                let mut h = Harness::builder().with_size(Vec2::new(500.0, 180.0)).with_pixels_per_point(density).build_ui(move |ui| {
                    theme::apply(ui.ctx(), kind);
                    for size in [t.icon_size, t.icon_large_size] {
                        ui.horizontal_wrapped(|ui| {
                            for icon in Icon::ALL {
                                ui.vertical(|ui| {
                                    ui.add(icon.image(ui.ctx(), size, t));
                                    ui.label(icon.label());
                                });
                            }
                        });
                    }
                });
                h.run();
                let rendered = h.render().unwrap();
                assert_eq!(rendered.width(), (500.0 * density) as u32);
                for icon in Icon::ALL {
                    assert!(catalog().contains(icon.name()), "no fallback for {icon:?}");
                    for size in [t.icon_size, t.icon_large_size] {
                        let pixels = (size * density) as u32;
                        let source = catalog().source(icon.name());
                        let egui::ImageSource::Bytes { uri, bytes } = source else { panic!("embedded icon has no bytes") };
                        h.ctx.include_bytes(uri.clone(), bytes);
                        let image = h.ctx.try_load_image(&uri, SizeHint::Size { width: pixels, height: pixels, maintain_aspect_ratio: true }).unwrap();
                        let ImagePoll::Ready { image } = image else { panic!("embedded SVG was not ready") };
                        assert_eq!(image.size, [pixels as usize, pixels as usize]);
                        assert!(image.pixels.iter().any(|pixel| pixel.a() > 0), "{icon:?} is visible at {pixels}px");
                    }
                }
                if let Some(root) = std::env::var_os("NODECRAFT_ICONS955_RENDER_ROOT") {
                    rendered.save(std::path::Path::new(&root).join(format!("icons-{kind:?}-{density}.png"))).unwrap();
                }
            }
        }
    }

    #[test]
    fn zooming_rasters_an_icon_at_a_handful_of_sizes() {
        assert_eq!(raster_scale(1.0), 1.0, "sharp where most work is done");
        let sizes: std::collections::BTreeSet<u32> = (150..=2000).map(|step| (raster_scale(step as f32 / 1000.0) * 1000.0).round() as u32).collect();
        assert!(sizes.len() <= 9, "{sizes:?}");
        for step in 1..400 {
            let scale = step as f32 / 100.0;
            let raster = raster_scale(scale);
            assert!(raster >= scale * 0.99 && raster <= scale * 1.42, "{scale} is drawn from {raster}");
        }
        assert_eq!([f32::NAN, 0.0, -1.0, f32::INFINITY].map(raster_scale), [1.0; 4]);
    }

    #[test]
    fn icon_only_controls_keep_action_labels_and_clicks() {
        let mut h = Harness::builder().build_ui_state(
            |ui, clicked: &mut bool| {
                if Icon::Search.icon_button(ui, "Search canvas", &theme::DARK).clicked() {
                    *clicked = true;
                }
                Icon::Save.icon_button(ui, "", &theme::DARK);
            },
            false,
        );
        h.get_by_label("Search canvas").click();
        h.run();
        assert!(*h.state());
        h.get_by_label("Save");
    }

    #[test]
    #[ignore = "manual local screenshot capture; requires NODECRAFT_ICONS955_APP_RENDER_ROOT"]
    fn render_icon_controls_in_the_app() {
        let root = std::path::PathBuf::from(std::env::var_os("NODECRAFT_ICONS955_APP_RENDER_ROOT").unwrap());
        let mut h = Harness::builder()
            .with_size(Vec2::new(1000.0, 700.0))
            .build_ui_state(|ui, app: &mut crate::NodeCraftApp| app.show(ui), crate::NodeCraftApp::headless().unwrap());
        h.run();
        h.render().unwrap().save(root.join("canvas.png")).unwrap();
        h.get_by_label("File").click();
        h.run();
        h.render().unwrap().save(root.join("files.png")).unwrap();
    }
}
