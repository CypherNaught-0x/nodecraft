//! Where a card shows what it made or holds: pictures, clips, sounds, 3D models and text.
use super::rows::ground;
use super::*;
use crate::controls;
use crate::icons::Icon;
use crate::type_roles::Role;
use nodecraft_types::ParamSpec;

/// What there is to show, as [`CardView`] has it.
pub(super) struct Slot<'a> {
    pub node: &'a Node,
    pub descriptor: Option<&'a NodeDescriptor>,
    pub images: &'a (Vec<Vec<crate::preview::Preview>>, usize),
    pub grid: Option<(u32, u32, Option<[u32; 2]>)>,
    pub partial: Option<generate::Partial<'a>>,
    pub connected: &'a (Vec<connected::Thumb>, usize),
    pub local_text: Option<&'a [crate::text_preview::Row]>,
    pub video: Option<&'a crate::video::VideoView>,
    pub audio: Option<&'a crate::audio::AudioView>,
    pub mesh: Option<crate::mesh_view::CardMesh<'a>>,
    /// The file a source holds none of yet.
    pub missing: Option<&'a ParamSpec>,
    /// A run is making something to show here.
    pub making: bool,
    /// What is said about that, for a card with no place of its own for it.
    pub note: Option<&'a str>,
    /// How wide the chip for the results is that a sound keeps room for.
    pub chip: f32,
}

/// Where the lower right corner of that chip is in the `area` of a sound: under the time.
pub(super) fn chip_corner(area: Rect, t: &Tokens) -> Pos2 {
    area.right_bottom() - Vec2::splat(t.space_s - t.inset)
}

/// Shown where a picture of what the card holds will be.
const NO_PREVIEW: &str = "No preview yet";

/// How much of a clip's place its controls take, under its picture.
pub(super) fn video_controls(t: &Tokens) -> f32 {
    t.control_height + t.space_xs
}

/// Draws it in `area`; `nothing` is there yet. Words leave the last `foot`
/// of it free, for what is said there. What takes the pointer itself joins `context`, so that its secondary click opens the
/// card's menu too.
#[allow(clippy::too_many_arguments)]
pub(super) fn show(
    ui: &mut egui::Ui,
    area: Rect,
    foot: f32,
    slot: Slot<'_>,
    nothing: bool,
    zoom: f32,
    save_pointer: Option<Pos2>,
    save_hit: &mut Option<crate::result_save::Hit>,
    context: &mut egui::Response,
    intents: &mut Vec<Intent>,
    t: &Tokens,
) {
    use crate::result_save::Hit;
    let Slot { node, descriptor, images, grid, partial, connected: connected_media, local_text, video, audio, mesh, missing, making, note, chip } = slot;
    let over = save_pointer.is_some_and(|point| area.contains(point));
    if crate::text_preview::eligible(descriptor) {
        if let Some(words) = crate::text_preview::nothing(local_text) {
            empty(ui, area, Icon::Text, words, t);
            ui.interact(area, ui.id().with("nothing"), Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, words));
            return;
        }
        ground(ui.painter(), area, t);
        if let Some(row) = crate::text_preview::show(ui, area.with_max_y(area.bottom() - foot), local_text, t) {
            intents.push(Intent::InspectLocalText(row));
        }
    } else if node.kind == nodecraft_nodes::generation::TEXT_KIND {
        ground(ui.painter(), area, t);
        let rest = connected::show(ui, area.with_max_y(area.bottom() - foot).shrink(t.space_s), &connected_media.0, connected_media.1, zoom, t);
        answer(ui, rest, generate::answer_of(node), partial, intents, t);
    } else if node.kind == nodecraft_nodes::deck::ID {
        // The shell paints cached live slide thumbnails here.
        ground(ui.painter(), area, t);
    } else if let Some(first) = images.0.first().and_then(|row| row.first()) {
        if over {
            *save_hit = Some(Hit::Image(0, 0));
        }
        let several = images.1 != 1 || images.0.len() != 1 || images.0.first().is_some_and(|row| row.len() != 1);
        // Picking a split shows the image it cuts, with its grid.
        if several && grid.is_none() {
            *save_hit = gallery(ui, area, &images.0, images.1, save_pointer, t);
        } else {
            picture(ui, area, foot, first, grid, (0, 0), t);
        }
    } else if let Some(video) = video {
        show_video(ui, area, video, intents, t);
        if over {
            *save_hit = Some(Hit::Video);
        }
    } else if let Some(audio) = audio {
        *context = context.union(show_audio(ui, area, audio, chip, intents, t));
        if over {
            *save_hit = Some(Hit::Audio);
        }
    } else if let Some(mesh) = mesh {
        // The view paints a ground of its own.
        let own = Tokens { card_radius: t.control_radius, canvas_bg: t.prompt_fill, ..*t };
        *context = context.union(crate::mesh_view::show(ui, area, zoom, mesh, &own));
        if over {
            *save_hit = Some(Hit::Mesh);
        }
    } else if let Some(note) = note.filter(|_| node.kind == nodecraft_nodes::generation::AUDIO_KIND && node.history.is_empty()) {
        empty(ui, area, Icon::Audio, note, t);
        ui.interact(area, ui.id().with("audio"), Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, note));
    } else if node.kind == nodecraft_nodes::generation::AUDIO_KIND {
        show_audio(ui, area, &crate::audio::AudioView::Unavailable(NO_SOUND), chip, intents, t);
    } else if let Some(ParamSpec { control: ParamControl::Asset { modality }, .. }) = missing {
        let words = super::rows::held(*modality, None);
        empty(ui, area, Icon::of(*modality), &words, t);
        ui.interact(area, ui.id().with("missing"), Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, words.as_str()));
    } else if node.kind == nodecraft_nodes::folder::ID {
        let words = super::folder_summary(node);
        if super::settings::empty_folder(node) {
            let import = super::settings::import_button("Import folder…");
            let (width, height) = (import.width(ui, t), t.card_row_height);
            let bottom = empty_over(ui, area, Icon::Open, &words, height + t.space_s, t);
            let place = Rect::from_center_size(Pos2::new(area.center().x, bottom + t.space_s + height / 2.0), Vec2::new(width, height));
            let mut child = ui.new_child(egui::UiBuilder::new().id_salt("import").max_rect(place));
            child.set_clip_rect(area.intersect(ui.clip_rect()));
            if import.show(&mut child, t).on_hover_text(super::settings::IMPORT_ABOUT).clicked() {
                intents.push(Intent::ImportFolder);
            }
        } else {
            empty(ui, area, Icon::Open, &words, t);
        }
        ui.interact(area, ui.id().with("folder"), Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, words.as_str()));
    } else if let Some(state) = super::states::state(node, descriptor).filter(|_| nothing) {
        // The poster and the title row say it for a screen reader.
        empty(ui, area, icon(descriptor), state, t);
    } else if making && node.active.is_none() {
        // What is said on it says so: the sign goes over that, where there is room.
        ground(ui.painter(), area, t);
        let clear = area.with_max_y(area.bottom() - states::CHIP - t.space_s);
        if clear.height() >= t.icon_large_size + t.space_s * 2.0 {
            icon(descriptor).paint(ui.ctx(), ui.painter(), Rect::from_center_size(clear.center(), Vec2::splat(t.icon_large_size)), t.text_muted, t);
        }
    } else {
        picture(ui, area, foot, &crate::preview::Preview::Unavailable(NO_PREVIEW), None, (0, 0), t);
    }
}

impl Slot<'_> {
    /// It shows words, which nothing may lie on.
    pub fn is_words(&self) -> bool {
        self.node.kind == nodecraft_nodes::generation::TEXT_KIND || crate::text_preview::eligible(self.descriptor)
    }

    /// The part of `area` something can lie on, and whether that is a picture: a video's controls stay
    /// free, and what is said about a picture stands on it, not under it.
    pub fn floor(&self, area: Rect, t: &Tokens) -> (Rect, bool) {
        use crate::{preview::Preview, video::VideoView};
        let several = self.images.1 > 1 && self.grid.is_none();
        match (self.images.0.first().and_then(|row| row.first()), self.video) {
            (Some(Preview::Ready { .. }), _) if several => (area, true),
            (Some(Preview::Ready { size, .. }), _) => (on(area, whole(area, *size)), true),
            (Some(_), _) => (area, false),
            (None, Some(VideoView::Frame { size, .. })) => {
                let above = area.with_max_y(area.bottom() - video_controls(t));
                (on(above, whole(above, *size)), true)
            }
            (None, _) => (area, self.mesh.is_some()),
        }
    }
}

/// Where in `area` things are said about its `picture`: on it, or beside one too narrow for them.
pub(super) fn on(area: Rect, picture: Rect) -> Rect {
    if picture.width() < area.width() * 0.75 { Rect::from_x_y_ranges(area.x_range(), picture.y_range()) } else { picture }
}

/// The sign of what `descriptor`'s card makes.
pub(super) fn icon(descriptor: Option<&NodeDescriptor>) -> Icon {
    descriptor.and_then(|d| d.outputs.first()).map_or(Icon::Image, |port| Icon::of(port.port_type.modality))
}

/// A place with nothing in it: `sign`, where there is room for it, over what is said about it.
fn empty(ui: &egui::Ui, area: Rect, sign: Icon, words: &str, t: &Tokens) {
    empty_over(ui, area, sign, words, 0.0, t);
}

/// The same with room for something `below` tall under the words, whose bottom it returns.
fn empty_over(ui: &egui::Ui, area: Rect, sign: Icon, words: &str, below: f32, t: &Tokens) -> f32 {
    ground(ui.painter(), area, t);
    nothing(ui.ctx(), &ui.painter().with_clip_rect(ui.clip_rect()), area, sign, words, below, t)
}

/// What [`empty_over`] says, on a ground that is there already: for the shell, which draws a deck's
/// slides into its slot.
pub(crate) fn nothing(ctx: &egui::Context, painter: &egui::Painter, area: Rect, sign: Icon, words: &str, below: f32, t: &Tokens) -> f32 {
    let painter = painter.with_clip_rect(area.intersect(painter.clip_rect()));
    let mut job = egui::text::LayoutJob::single_section(words.to_owned(), Role::Hint.format(t.text_muted));
    job.wrap.max_width = (area.width() - t.space_l * 2.0).max(1.0);
    job.halign = egui::Align::Center;
    let galley = painter.layout_job(job);
    let side = t.icon_large_size;
    let tall = side + t.space_s + galley.size().y + below;
    let mut top = area.center().y - (galley.size().y + below) / 2.0;
    if tall + t.space_l <= area.height() {
        top = area.center().y - tall / 2.0;
        let place = Rect::from_center_size(Pos2::new(area.center().x, top + side / 2.0), Vec2::splat(side));
        sign.paint(ctx, &painter, place, t.text_muted, t);
        top += side + t.space_s;
    }
    let bottom = top + galley.size().y;
    // A centred galley's origin is its middle.
    painter.galley(Pos2::new(area.center().x, top), galley, t.text_muted);
    bottom
}

/// A picture in a slot: whole, with the slot's corners, on its ground where it leaves some free. What is
/// said while there is none keeps clear of the last `foot` of a low slot.
#[allow(clippy::too_many_arguments)]
fn picture(
    ui: &mut egui::Ui,
    area: Rect,
    foot: f32,
    image: &crate::preview::Preview,
    grid: Option<(u32, u32, Option<[u32; 2]>)>,
    tile: (usize, usize),
    t: &Tokens,
) {
    use crate::preview::Preview;
    let response = ui.interact(area, ui.id().with("image").with(tile), Sense::hover());
    let said = match image {
        Preview::Ready { texture, size, source_size, mean, developed } => {
            let fitted = whole(area, *size);
            let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
            beside(&painter, area, fitted, *mean, t);
            develop(&painter, fitted, corners(area, fitted, t), (*texture, *mean, *developed));
            edge(&painter, area, t);
            let [w, h] = *source_size;
            if let Some((rows, columns, full)) = grid {
                draw_grid(&painter, fitted, rows, columns, full.unwrap_or(*source_size), t);
                format!("Image {w}×{h}, split preview {rows} rows by {columns} columns")
            } else {
                format!("Image {w}×{h}")
            }
        }
        Preview::Pending | Preview::Unavailable(_) => {
            let words = match image {
                Preview::Unavailable(why) => *why,
                _ => "Loading preview…",
            };
            let low = area.height() < foot * 2.0 + Role::Hint.line_height();
            empty_over(ui, area, Icon::Image, words, if low { foot } else { 0.0 }, t);
            words.to_owned()
        }
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, said.clone()));
}

/// `size` as large as fits in `area`, in its middle.
fn whole(area: Rect, size: [u32; 2]) -> Rect {
    let (w, h) = (size[0].max(1) as f32, size[1].max(1) as f32);
    let scale = (area.width() / w).min(area.height() / h);
    Rect::from_center_size(area.center(), Vec2::new(w * scale, h * scale))
}

/// The ground beside a picture of the average colour `mean`: the slot's own with a third of that in it,
/// so that the two read as one thing and the picture stays the brighter.
pub(crate) fn mat(mean: egui::Color32, t: &Tokens) -> egui::Color32 {
    // A see-through picture lies on the slot's ground, and a bypassed card has no grounds.
    let clear = egui::Color32::TRANSPARENT;
    if mean == clear || t.prompt_fill == clear { t.prompt_fill } else { t.prompt_fill.lerp_to_gamma(mean, 0.35) }
}

/// What a picture that doesn't fill its slot, or can be seen through, has behind it.
fn beside(painter: &egui::Painter, area: Rect, picture: Rect, mean: egui::Color32, t: &Tokens) {
    if picture.width() + 1.0 < area.width() || picture.height() + 1.0 < area.height() || mean == egui::Color32::TRANSPARENT {
        ground(painter, area, t);
        painter.rect_filled(area, t.control_radius, mat(mean, t));
    }
}

/// The corners of a `picture` in its slot: round only where they are the slot's.
fn corners(area: Rect, picture: Rect, t: &Tokens) -> egui::CornerRadius {
    let [left, right] = [picture.left() < area.left() + 1.0, picture.right() > area.right() - 1.0];
    let [top, bottom] = [picture.top() < area.top() + 1.0, picture.bottom() > area.bottom() - 1.0];
    let round = |here: bool| if here { t.control_radius } else { 0 };
    egui::CornerRadius { nw: round(left && top), ne: round(right && top), sw: round(left && bottom), se: round(right && bottom) }
}

/// The edge of a slot with a picture, which is seen where the picture has the colour of the card.
fn edge(painter: &egui::Painter, area: Rect, t: &Tokens) {
    painter.rect_stroke(area, t.control_radius, Stroke::new(t.stroke_hairline, t.card_edge), StrokeKind::Inside);
}

/// A picture as far as it has come in out of its average colour, and all of it once it has.
fn develop(painter: &egui::Painter, rect: Rect, corners: egui::CornerRadius, (texture, mean, developed): (egui::TextureId, egui::Color32, f32)) {
    if developed < 1.0 {
        painter.rect_filled(rect, corners, mean);
    }
    let all = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    painter.add(egui::epaint::RectShape::filled(rect, corners, egui::Color32::WHITE.gamma_multiply(developed)).with_texture(texture, all));
}

/// Several images in `area`, a row each (one per batch item, #519), every tile the same size;
/// a note says how many more the result holds than fit.
fn gallery(
    ui: &mut egui::Ui,
    area: Rect,
    rows: &[Vec<crate::preview::Preview>],
    count: usize,
    pointer: Option<Pos2>,
    t: &Tokens,
) -> Option<crate::result_save::Hit> {
    let mut hit = None;
    let shown: usize = rows.iter().map(Vec::len).sum();
    let columns = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let gap = t.control_gap;
    // Bounded by the gallery's row and column caps, so the casts are exact.
    let tile = Vec2::new(
        ((area.width() - gap * (columns - 1) as f32) / columns as f32).max(1.0),
        ((area.height() - gap * (rows.len().max(1) - 1) as f32) / rows.len().max(1) as f32).max(1.0),
    );
    for (r, row) in rows.iter().enumerate() {
        for (c, image) in row.iter().enumerate() {
            let min = area.min + Vec2::new(c as f32 * (tile.x + gap), r as f32 * (tile.y + gap));
            let rect = Rect::from_min_size(min, tile);
            picture(ui, rect, 0.0, image, None, (r, c), t);
            if pointer.is_some_and(|point| rect.contains(point)) {
                hit = Some(crate::result_save::Hit::Image(r, c));
            }
        }
    }
    if count > shown {
        let more = format!("+{} more", count - shown);
        let at = area.right_top() + Vec2::new(-t.space_s, t.space_s);
        let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
        let text = painter.layout_job(egui::text::LayoutJob::single_section(more, Role::Label.weight(500.0).format(t.chip_text)));
        let backdrop = egui::Align2::RIGHT_TOP.anchor_size(at, Vec2::new(text.size().x + t.space_s * 2.0, states::CHIP));
        painter.rect_filled(backdrop, states::CHIP / 2.0, t.chip_fill);
        painter.galley(backdrop.center() - text.size() / 2.0, text, t.chip_text);
        let response = ui.interact(backdrop, ui.id().with("gallery_more"), Sense::hover());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{} more images", count - shown)));
    }
    hit
}

/// An image preview fitted in `area`, keeping its aspect; or a placeholder saying why not. For the
/// places outside a card, which have a ground of their own.
pub(crate) fn show_image(ui: &mut egui::Ui, area: Rect, image: &crate::preview::Preview, grid: Option<(u32, u32, Option<[u32; 2]>)>, t: &Tokens) {
    show_in(ui, area, 0.0, image, grid, t);
}

/// [`show_image`] in a tile whose corners are round: the picture never sticks out of them.
pub(crate) fn show_tile_image(ui: &mut egui::Ui, area: Rect, radius: f32, image: &crate::preview::Preview, t: &Tokens) {
    show_in(ui, area, radius, image, None, t);
}

fn show_in(ui: &mut egui::Ui, area: Rect, radius: f32, image: &crate::preview::Preview, grid: Option<(u32, u32, Option<[u32; 2]>)>, t: &Tokens) {
    use crate::preview::Preview;
    let response = ui.interact(area, ui.id().with("image").with((0, 0)), Sense::hover());
    let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
    match image {
        Preview::Ready { texture, size, source_size, .. } => {
            let (w, h) = (size[0].max(1) as f32, size[1].max(1) as f32);
            let scale = (area.width() / w).min(area.height() / h);
            let fitted = Rect::from_center_size(area.center(), Vec2::new(w * scale, h * scale));
            // Where the picture ends short of the area, its corners are clear of the round ones.
            let short = (area.width() - fitted.width()).max(area.height() - fitted.height()) / 2.0;
            let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
            painter.add(egui::epaint::RectShape::filled(fitted, (radius - short).max(0.0), egui::Color32::WHITE).with_texture(*texture, whole));
            if let Some((rows, columns, full)) = grid {
                draw_grid(&painter, fitted, rows, columns, full.unwrap_or(*source_size), t);
                let label = format!("Image {}×{}, split preview {rows} rows by {columns} columns", source_size[0], source_size[1]);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, label.clone()));
            } else {
                response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, format!("Image {}×{}", source_size[0], source_size[1])));
            }
        }
        Preview::Pending | Preview::Unavailable(_) => {
            painter.rect_filled(area, t.card_radius, t.canvas_bg);
            let text = match image {
                Preview::Unavailable(why) => *why,
                _ => "Loading preview…",
            };
            painter.text(area.center(), egui::Align2::CENTER_CENTER, text, FontId::proportional(t.body_size), t.text_muted);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, text));
        }
    }
}

/// A card's video (#105): the frame fitted to `area` above a row with play/pause, a scrubber and
/// the time. Without a frame, why not.
fn show_video(ui: &mut egui::Ui, area: Rect, video: &crate::video::VideoView, intents: &mut Vec<Intent>, t: &Tokens) {
    use crate::video::{VideoIntent, VideoView, clock};
    let (above, controls) = area.split_top_bottom_at_y(area.bottom() - video_controls(t));
    let VideoView::Frame { texture, size, position_us, duration_us, playing, mean, developed } = video else {
        let response = ui.interact(area, ui.id().with("video"), Sense::hover());
        let text = match video {
            VideoView::Unavailable(why) => *why,
            _ => "Loading video…",
        };
        empty(ui, area, Icon::Video, text, t);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, text));
        return;
    };
    let response = ui.interact(above, ui.id().with("video"), Sense::hover());
    ground(ui.painter(), area, t);
    let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
    let fitted = whole(above, *size);
    develop(&painter, fitted, corners(area, fitted, t), (*texture, *mean, *developed));
    edge(&painter, area, t);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, format!("Video, {}", clock(*duration_us))));
    let controls = controls.shrink2(Vec2::new(t.space_xs, 0.0));
    let mut row = ui.new_child(egui::UiBuilder::new().id_salt("video_controls").max_rect(controls).layout(egui::Layout::left_to_right(egui::Align::Center)));
    row.set_clip_rect(controls.intersect(ui.clip_rect()));
    let (icon, name) = if *playing { (Icon::Pause, "Pause video") } else { (Icon::Play, "Play video") };
    if controls::icon_button(&mut row, t, icon, name, None, controls::Size::Card, false).clicked() {
        intents.push(Intent::Video(VideoIntent::Toggle));
    }
    let time = format!("{} / {}", clock(*position_us), clock(*duration_us));
    let time_width = controls::width_of(&row, &time, Role::Hint.weight(400.0)) + t.space_xs;
    row.spacing_mut().slider_width = (row.available_width() - time_width - 2.0 * row.spacing().item_spacing.x).max(t.control_row_height);
    row.visuals_mut().selection.bg_fill = t.text_muted;
    row.visuals_mut().widgets.inactive.fg_stroke = Stroke::new(t.stroke_strong, t.text);
    let mut seconds = *position_us as f64 / 1_000_000.0;
    let end = *duration_us as f64 / 1_000_000.0;
    let slider = row.add(egui::Slider::new(&mut seconds, 0.0..=end).show_value(false).trailing_fill(true).handle_shape(HANDLE));
    slider.widget_info(|| egui::WidgetInfo::slider(true, seconds, "Video position"));
    if slider.changed() && seconds.is_finite() {
        intents.push(Intent::Video(VideoIntent::Seek((seconds.max(0.0) * 1_000_000.0).min(u64::MAX as f64) as u64)));
    }
    row.label(Role::Hint.text(time, t.text_muted));
}

/// Where a clip is on its line: a mark, not a knob as large as the button beside it.
const HANDLE: egui::style::HandleShape = egui::style::HandleShape::Rect { aspect_ratio: 0.1 };

/// A round play or pause button in `place`, named `name`.
fn play_button(ui: &egui::Ui, place: Rect, playing: bool, name: &str, t: &Tokens) -> egui::Response {
    let response = ui.interact(place, ui.id().with("play"), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), name));
    let fill = match crate::theme::State::of(&response) {
        crate::theme::State::Rest => t.control_fill,
        crate::theme::State::Hovered => t.control_fill_hover,
        crate::theme::State::Pressed => t.control_fill_pressed,
    };
    let radius = place.width() / 2.0;
    ui.painter().circle(place.center(), radius, fill, Stroke::new(t.stroke_hairline, t.button_stroke));
    let icon = if playing { Icon::Pause } else { Icon::Play };
    icon.paint(ui.ctx(), ui.painter(), Rect::from_center_size(place.center(), Vec2::splat(t.icon_small_size)), t.text, t);
    crate::focus::ring_if_focused(ui, ui.painter(), &response, place, radius, 1.0, t);
    response.on_hover_text(name.to_owned())
}

/// A card's sound (#106): play/pause, its waveform, which a click or a drag seeks, and the time.
/// Without the sound, why not. A `chip` this wide has room under the time.
pub(super) fn show_audio(ui: &mut egui::Ui, area: Rect, audio: &crate::audio::AudioView, chip: f32, intents: &mut Vec<Intent>, t: &Tokens) -> egui::Response {
    use crate::audio::{AudioIntent, AudioView, time_at};
    use crate::video::clock;
    let AudioView::Sound { peaks, position_us, duration_us, playing, notice } = audio else {
        let text = match audio {
            AudioView::Unavailable(why) => *why,
            _ => "Loading sound…",
        };
        let response = ui.interact(area, ui.id().with("audio"), Sense::hover());
        ground(ui.painter(), area, t);
        nothing(ui.ctx(), &ui.painter().with_clip_rect(ui.clip_rect()), area.with_max_x(area.right() - chip), Icon::Audio, text, 0.0, t);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, text));
        return response;
    };
    ground(ui.painter(), area, t);
    let (position, duration) = (*position_us, *duration_us);
    let inner = area.shrink2(Vec2::new(t.space_m, t.space_s));
    let button = Rect::from_min_size(Pos2::new(inner.left(), inner.center().y - t.submit_size / 2.0), Vec2::splat(t.submit_size));
    // How long it is, and how far once it plays or was moved: always as wide as the whole of it.
    let shown = if position == 0 && !*playing { duration } else { position };
    let (words, ink) = notice.map_or_else(|| (clock(shown), t.text_muted), |why| (why.to_owned(), t.danger));
    let mut job = egui::text::LayoutJob::single_section(words, Role::Hint.format(ink));
    job.wrap = egui::text::TextWrapping::truncate_at_width(inner.width() / 3.0);
    let time = ui.painter().layout_job(job);
    let time_width = time.size().x.max(controls::width_of(ui, &clock(duration), Role::Hint.weight(400.0)));
    let side = if chip > 0.0 { chip_corner(area, t).x } else { inner.right() };
    let middle = if chip > 0.0 { (area.top() + chip_corner(area, t).y - states::CHIP) / 2.0 } else { inner.center().y };
    let time_rect =
        Rect::from_min_max(Pos2::new(inner.right() - time_width, middle - time.size().y / 2.0), Pos2::new(inner.right(), middle + time.size().y / 2.0));
    let beside = time_rect.left().min(side - chip);
    let tall = inner.height().min(t.composer_body_height / 2.0);
    let bars = Rect::from_min_max(
        Pos2::new(button.right() + t.space_m, inner.center().y - tall / 2.0),
        Pos2::new((beside - t.space_m).max(button.right() + t.space_m + 1.0), inner.center().y + tall / 2.0),
    );
    let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
    let response = ui.interact(bars, ui.id().with("audio"), Sense::click_and_drag());
    let seconds = position as f64 / 1_000_000.0;
    response.widget_info(|| egui::WidgetInfo::slider(true, seconds, format!("Sound, {}", clock(duration))));
    let moved = response.clicked() || response.drag_started() || (response.dragged() && response.drag_delta().x != 0.0);
    if let Some(at) = response.interact_pointer_pos().filter(|_| moved) {
        let target = time_at(at.x, bars.left(), bars.width(), duration);
        let intent = if response.clicked() { AudioIntent::Seek(target) } else { AudioIntent::PreviewSeek(target) };
        intents.push(Intent::Audio(intent));
    }
    if response.drag_stopped() {
        intents.push(Intent::Audio(AudioIntent::FinishSeek));
    }
    let along = if duration == 0 { 0.0 } else { (position as f64 / duration as f64).clamp(0.0, 1.0) as f32 };
    let playhead = bars.left() + bars.width() * along;
    match peaks {
        Some(peaks) if !peaks.is_empty() => {
            // A bar and a gap every five points, each the loudest of the slices under it.
            let count = ((bars.width() / 5.0).floor() as usize).max(1);
            let width = bars.width() / count as f32;
            for i in 0..count {
                let from = i * peaks.len() / count;
                let to = ((i + 1) * peaks.len() / count).max(from + 1);
                let peak = peaks.get(from..to.min(peaks.len())).and_then(|s| s.iter().max()).copied().unwrap_or(0);
                let thick = (width / 2.0).max(1.0);
                let height = (f32::from(peak) / 255.0 * bars.height()).max(thick);
                let bar = Rect::from_center_size(Pos2::new(bars.left() + width * (i as f32 + 0.5), bars.center().y), Vec2::new(thick, height));
                painter.rect_filled(bar, thick / 2.0, if bar.center().x <= playhead { t.wire_audio } else { t.waveform });
            }
        }
        _ => {
            painter.hline(bars.x_range(), bars.center().y, Stroke::new(t.stroke_hairline, t.waveform));
        }
    }
    painter.vline(playhead, bars.y_range(), Stroke::new(t.stroke_hairline, t.text));
    let name = if *playing { "Pause sound" } else { "Play sound" };
    if play_button(ui, button, *playing, name, t).clicked() {
        intents.push(Intent::Audio(AudioIntent::Toggle));
    }
    let said = notice.map_or_else(|| format!("{} / {}", clock(position), clock(duration)), str::to_owned);
    painter.galley(time_rect.min, time, ink);
    let label = ui.interact(time_rect, ui.id().with("audio_time"), Sense::hover());
    label.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, said.as_str()));
    let hover = if notice.is_some() { format!("{said}\n{} / {}", clock(position), clock(duration)) } else { said.clone() };
    label.on_hover_text(hover);
    response
}

/// Where the split's cuts fall on `fitted`, the image drawn on screen: the same edges
/// `split_grid` cuts at, scaled from the image's `full` size.
pub fn grid_lines(fitted: Rect, rows: u32, columns: u32, full: [u32; 2]) -> (Vec<f32>, Vec<f32>) {
    let at = |length: u32, count: u32, index: u32, start: f32, span: f32| {
        start + span * nodecraft_engine::split::edge(length, count, index) as f32 / length.max(1) as f32
    };
    let xs = (1..columns).map(|i| at(full[0], columns, i, fitted.left(), fitted.width())).collect();
    let ys = (1..rows).map(|i| at(full[1], rows, i, fitted.top(), fitted.height())).collect();
    (xs, ys)
}

fn draw_grid(painter: &egui::Painter, fitted: Rect, rows: u32, columns: u32, full: [u32; 2], t: &Tokens) {
    let (xs, ys) = grid_lines(fitted, rows, columns, full);
    let stroke = Stroke::new(t.port_stroke, t.accent);
    for x in xs {
        painter.line_segment([Pos2::new(x, fitted.top()), Pos2::new(x, fitted.bottom())], stroke);
    }
    for y in ys {
        painter.line_segment([Pos2::new(fitted.left(), y), Pos2::new(fitted.right(), y)], stroke);
    }
    painter.rect_stroke(fitted, 0.0, stroke, StrokeKind::Inside);
}

/// Draws a text card's answer area in `area`: the answer streaming in, or one cut short with
/// what can be done with it, or the active answer, or a placeholder. Text is selectable, and
/// scrolled when longer than the area; a streaming answer follows its end.
fn answer(ui: &mut egui::Ui, area: Rect, active: Option<&str>, partial: Option<generate::Partial<'_>>, intents: &mut Vec<Intent>, t: &Tokens) {
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt("answer").max_rect(area).layout(egui::Layout::top_down(egui::Align::Min)));
    child.set_clip_rect(area.intersect(ui.clip_rect()));
    {
        let ui = &mut child;
        let width = ui.available_width();
        if let Some(generate::Partial { stopped: Some(why), .. }) = partial {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let button = |text| controls::button(text).size(controls::Size::Card);
                    if button(generate::DISCARD).look(controls::Look::Quiet).show(ui, t).on_hover_text("Let this partial answer go").clicked() {
                        intents.push(Intent::DiscardPartial);
                    }
                    if button(generate::KEEP).show(ui, t).on_hover_text("Add this partial answer to the card's results").clicked() {
                        intents.push(Intent::KeepPartial);
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(Role::Label.text(why, t.text_muted)).truncate()).on_hover_text(why);
                    });
                });
            });
        }
        let (text, color) = match (partial, active) {
            (Some(partial), _) => (partial.text, if partial.stopped.is_some() { t.text_muted } else { t.text }),
            (None, Some(active)) => (active, t.text),
            (None, None) => (generate::NO_ANSWER, t.text_muted),
        };
        let streaming = partial.is_some_and(|partial| partial.stopped.is_none());
        // Under the answer, so the card layer's hit test says when the pointer is over it.
        let wheel = ui.interact(ui.available_rect_before_wrap(), ui.id().with("answer_wheel"), egui::Sense::hover());
        let out = egui::ScrollArea::vertical().id_salt("answer").max_height(ui.available_height()).auto_shrink([false, false]).stick_to_bottom(streaming).show(
            ui,
            |ui| {
                ui.set_width(width);
                ui.add(egui::Label::new(Role::Body.text(text, color)).selectable(true).wrap());
            },
        );
        // A long answer scrolls first; the canvas pans by what is left (#413).
        crate::scroll_chain::take(ui, wheel.contains_pointer(), &out, [false, true]);
    }
}
