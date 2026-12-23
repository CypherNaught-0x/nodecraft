//! Where a card shows what it made or holds: pictures, clips, sounds, 3D models and text.
use super::*;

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
}

/// Draws it at the top of `inner` and returns the space left under it. What takes the pointer itself
/// joins `context`, so that its secondary click opens the card's menu too.
#[allow(clippy::too_many_arguments)]
pub(super) fn show(
    ui: &mut egui::Ui,
    mut inner: Rect,
    metrics: &layout::Metrics,
    slot: Slot<'_>,
    zoom: f32,
    save_pointer: Option<Pos2>,
    save_hit: &mut Option<crate::result_save::Hit>,
    context: &mut egui::Response,
    intents: &mut Vec<Intent>,
    t: &Tokens,
) -> Rect {
    let Slot { node, descriptor, images, grid, partial, connected: connected_media, local_text, video, audio, mesh } = slot;
    if node.kind == nodecraft_nodes::deck::ID && metrics.preview > 0.0 {
        // The shell paints cached live slide thumbnails in this reserved preview area.
        let (_, rest) = inner.split_top_bottom_at_y(inner.top() + metrics.preview);
        inner = rest;
    } else if !images.0.is_empty() && metrics.preview > 0.0 {
        let (area, rest) = inner.split_top_bottom_at_y(inner.top() + metrics.preview);
        inner = rest;
        let area = area.shrink2(Vec2::new(0.0, t.control_gap));
        if save_pointer.is_some_and(|point| area.contains(point)) {
            *save_hit = Some(crate::result_save::Hit::Image(0, 0));
        }
        match images.0.as_slice() {
            [row] if row.len() == 1 && images.1 == 1 => {
                if let Some(image) = row.first() {
                    show_image(ui, area, image, grid, t);
                }
            }
            // Picking a split shows the image it cuts, with its grid.
            rows if grid.is_some() => {
                if let Some(image) = rows.first().and_then(|row| row.first()) {
                    show_image(ui, area, image, grid, t);
                }
            }
            rows => *save_hit = gallery(ui, area, rows, images.1, save_pointer, t),
        }
    } else if let Some(video) = video {
        let (area, rest) = inner.split_top_bottom_at_y(inner.top() + metrics.preview);
        inner = rest;
        show_video(ui, area.shrink2(Vec2::new(0.0, t.control_gap)), video, intents, t);
        if save_pointer.is_some_and(|point| area.contains(point)) {
            *save_hit = Some(crate::result_save::Hit::Video);
        }
    } else if let Some(audio) = audio {
        let (area, rest) = inner.split_top_bottom_at_y(inner.top() + metrics.preview);
        inner = rest;
        *context = context.union(show_audio(ui, area.shrink2(Vec2::new(0.0, t.control_gap)), audio, intents, t));
        if save_pointer.is_some_and(|point| area.contains(point)) {
            *save_hit = Some(crate::result_save::Hit::Audio);
        }
    } else if let Some(mesh) = mesh {
        let (area, rest) = inner.split_top_bottom_at_y(inner.top() + metrics.preview);
        inner = rest;
        *context = context.union(crate::mesh_view::show(ui, area.shrink2(Vec2::new(0.0, t.control_gap)), zoom, mesh, t));
        if save_pointer.is_some_and(|point| area.contains(point)) {
            *save_hit = Some(crate::result_save::Hit::Mesh);
        }
    } else if node.kind == nodecraft_nodes::generation::AUDIO_KIND {
        // The room `world_size` keeps for the sound to come.
        let (area, rest) = inner.split_top_bottom_at_y(inner.top() + metrics.preview);
        inner = rest;
        show_audio(ui, area.shrink2(Vec2::new(0.0, t.control_gap)), &crate::audio::AudioView::Unavailable(NO_SOUND), intents, t);
    } else if metrics.preview > 0.0 {
        let (area, rest) = inner.split_top_bottom_at_y(inner.top() + metrics.preview);
        inner = rest;
        show_image(ui, area.shrink2(Vec2::new(0.0, t.control_gap)), &crate::preview::Preview::Unavailable("No preview yet"), None, t);
    }
    if crate::text_preview::eligible(descriptor) {
        let (area, rest) = inner.split_top_bottom_at_y(inner.top() + metrics.answer);
        inner = rest;
        if let Some(row) = crate::text_preview::show(ui, area.shrink2(Vec2::new(0.0, t.control_gap)), local_text, t) {
            intents.push(Intent::InspectLocalText(row));
        }
    } else if node.kind == nodecraft_nodes::generation::TEXT_KIND {
        let (area, rest) = inner.split_top_bottom_at_y(inner.top() + metrics.answer);
        inner = rest;
        let area = connected::show(ui, area.shrink2(Vec2::new(0.0, t.control_gap)), &connected_media.0, connected_media.1, zoom, t);
        answer(ui, area, generate::answer_of(node), partial, intents, t);
    }
    inner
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
            show_image_with(ui, rect, image, None, (r, c), t);
            if pointer.is_some_and(|point| rect.contains(point)) {
                hit = Some(crate::result_save::Hit::Image(r, c));
            }
        }
    }
    if count > shown {
        let more = format!("+{} more", count - shown);
        let at = area.right_bottom() - Vec2::splat(gap);
        let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
        let text = painter.layout_no_wrap(more.clone(), FontId::proportional(t.caps_size), t.text);
        let backdrop = egui::Align2::RIGHT_BOTTOM.anchor_size(at, text.size()).expand(gap / 2.0);
        painter.rect_filled(backdrop, t.card_radius, t.card_fill);
        painter.galley(backdrop.min + Vec2::splat(gap / 2.0), text, t.text);
        let response = ui.interact(backdrop, ui.id().with("gallery_more"), Sense::hover());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{} more images", count - shown)));
    }
    hit
}

/// An image preview fitted in `area`, keeping its aspect; or a placeholder saying why not.
pub(crate) fn show_image(ui: &mut egui::Ui, area: Rect, image: &crate::preview::Preview, grid: Option<(u32, u32, Option<[u32; 2]>)>, t: &Tokens) {
    show_image_with(ui, area, image, grid, (0, 0), t);
}

/// [`show_image`] for one of several images on a card, told apart by `tile` (row, column).
fn show_image_with(
    ui: &mut egui::Ui,
    area: Rect,
    image: &crate::preview::Preview,
    grid: Option<(u32, u32, Option<[u32; 2]>)>,
    tile: (usize, usize),
    t: &Tokens,
) {
    use crate::preview::Preview;
    let response = ui.interact(area, ui.id().with("image").with(tile), Sense::hover());
    let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
    match image {
        Preview::Ready { texture, size, source_size } => {
            let (w, h) = (size[0].max(1) as f32, size[1].max(1) as f32);
            let scale = (area.width() / w).min(area.height() / h);
            let fitted = Rect::from_center_size(area.center(), Vec2::new(w * scale, h * scale));
            painter.image(*texture, fitted, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), egui::Color32::WHITE);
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
    let button = ui.spacing().interact_size.y;
    let (picture, controls) = area.split_top_bottom_at_y(area.bottom() - button - t.control_gap);
    let response = ui.interact(picture, ui.id().with("video"), Sense::hover());
    let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
    painter.rect_filled(picture, t.card_radius, t.canvas_bg);
    let VideoView::Frame { texture, size, position_us, duration_us, playing } = video else {
        let text = match video {
            VideoView::Unavailable(why) => *why,
            _ => "Loading video…",
        };
        let galley = painter.layout(text.to_owned(), FontId::proportional(t.body_size), t.text_muted, picture.width() - 2.0 * t.card_padding);
        painter.galley(picture.center() - galley.size() / 2.0, galley, t.text_muted);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, text));
        return;
    };
    let (w, h) = (size[0].max(1) as f32, size[1].max(1) as f32);
    let scale = (picture.width() / w).min(picture.height() / h);
    let fitted = Rect::from_center_size(picture.center(), Vec2::new(w * scale, h * scale));
    painter.image(*texture, fitted, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), egui::Color32::WHITE);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, format!("Video, {}", clock(*duration_us))));
    let mut row = ui.new_child(egui::UiBuilder::new().id_salt("video_controls").max_rect(controls).layout(egui::Layout::left_to_right(egui::Align::Center)));
    row.set_clip_rect(controls.intersect(ui.clip_rect()));
    let name = if *playing { "Pause video" } else { "Play video" };
    if play_button(&mut row, *playing, name, button).clicked() {
        intents.push(Intent::Video(VideoIntent::Toggle));
    }
    let time = format!("{} / {}", clock(*position_us), clock(*duration_us));
    let time_width = row.fonts_mut(|f| f.layout_no_wrap(time.clone(), FontId::proportional(t.body_size), t.text_muted).size().x);
    row.spacing_mut().slider_width = (row.available_width() - time_width - 2.0 * row.spacing().item_spacing.x).max(t.control_row_height);
    let mut seconds = *position_us as f64 / 1_000_000.0;
    let end = *duration_us as f64 / 1_000_000.0;
    let slider = row.add(egui::Slider::new(&mut seconds, 0.0..=end).show_value(false));
    slider.widget_info(|| egui::WidgetInfo::slider(true, seconds, "Video position"));
    if slider.changed() && seconds.is_finite() {
        intents.push(Intent::Video(VideoIntent::Seek((seconds.max(0.0) * 1_000_000.0).min(u64::MAX as f64) as u64)));
    }
    row.label(egui::RichText::new(time).color(t.text_muted));
}

/// A square play or pause button `size` across, named `name`.
fn play_button(row: &mut egui::Ui, playing: bool, name: &str, size: f32) -> egui::Response {
    let (square, toggle) = row.allocate_exact_size(Vec2::splat(size), Sense::click());
    toggle.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    // Drawn, not a glyph: the default fonts have no pause sign.
    let style = row.style().interact(&toggle);
    row.painter().rect(square, style.corner_radius, style.weak_bg_fill, style.bg_stroke, StrokeKind::Inside);
    let icon = Rect::from_center_size(square.center(), Vec2::splat(size * 0.4));
    if playing {
        let bar = Vec2::new(icon.width() / 3.0, icon.height());
        row.painter().rect_filled(Rect::from_min_size(icon.left_top(), bar), 0.0, style.fg_stroke.color);
        row.painter().rect_filled(Rect::from_min_size(icon.right_top() - Vec2::new(bar.x, 0.0), bar), 0.0, style.fg_stroke.color);
    } else {
        let points = vec![icon.left_top(), Pos2::new(icon.right(), icon.center().y), icon.left_bottom()];
        row.painter().add(egui::Shape::convex_polygon(points, style.fg_stroke.color, Stroke::NONE));
    }
    toggle.on_hover_text(name.to_owned())
}

/// A card's sound (#106): its waveform over `area`, which a click or a drag seeks, above a row
/// with play/pause and the time. Without the sound, why not.
pub(super) fn show_audio(ui: &mut egui::Ui, area: Rect, audio: &crate::audio::AudioView, intents: &mut Vec<Intent>, t: &Tokens) -> egui::Response {
    use crate::audio::{AudioIntent, AudioView, time_at};
    use crate::video::clock;
    let button = ui.spacing().interact_size.y;
    let (wave, controls) = area.split_top_bottom_at_y(area.bottom() - button - t.control_gap);
    let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
    painter.rect_filled(wave, t.card_radius, t.canvas_bg);
    let AudioView::Sound { peaks, position_us, duration_us, playing, notice } = audio else {
        let text = match audio {
            AudioView::Unavailable(why) => *why,
            _ => "Loading sound…",
        };
        let response = ui.interact(wave, ui.id().with("audio"), Sense::hover());
        let galley = painter.layout(text.to_owned(), FontId::proportional(t.body_size), t.text_muted, wave.width() - 2.0 * t.card_padding);
        painter.galley(wave.center() - galley.size() / 2.0, galley, t.text_muted);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, text));
        return response;
    };
    let (position, duration) = (*position_us, *duration_us);
    let bars = wave.shrink2(Vec2::new(t.card_padding, t.control_gap));
    let response = ui.interact(wave, ui.id().with("audio"), Sense::click_and_drag());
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
            // A bar and a gap every three points, each the loudest of the slices under it.
            let count = ((bars.width() / 3.0).floor() as usize).max(1);
            let width = bars.width() / count as f32;
            for i in 0..count {
                let from = i * peaks.len() / count;
                let to = ((i + 1) * peaks.len() / count).max(from + 1);
                let peak = peaks.get(from..to.min(peaks.len())).and_then(|s| s.iter().max()).copied().unwrap_or(0);
                let height = (f32::from(peak) / 255.0 * bars.height()).max(1.0);
                let x = bars.left() + width * i as f32;
                let bar = Rect::from_center_size(Pos2::new(x + width / 2.0, bars.center().y), Vec2::new((width - 1.0).max(1.0), height));
                painter.rect_filled(bar, 0.0, if bar.center().x <= playhead { t.wire_audio } else { t.waveform });
            }
        }
        _ => {
            painter.hline(bars.x_range(), bars.center().y, Stroke::new(t.stroke_hairline, t.waveform));
        }
    }
    painter.vline(playhead, bars.y_range(), Stroke::new(t.stroke_medium, t.text));
    let mut row = ui.new_child(egui::UiBuilder::new().id_salt("audio_controls").max_rect(controls).layout(egui::Layout::left_to_right(egui::Align::Center)));
    row.set_clip_rect(controls.intersect(ui.clip_rect()));
    let name = if *playing { "Pause sound" } else { "Play sound" };
    if play_button(&mut row, *playing, name, button).clicked() {
        intents.push(Intent::Audio(AudioIntent::Toggle));
    }
    let time = format!("{} / {}", clock(position), clock(duration));
    match notice {
        Some(why) => {
            row.add(egui::Label::new(egui::RichText::new(*why).color(t.danger)).truncate()).on_hover_text(time);
        }
        None => {
            row.label(egui::RichText::new(time).color(t.text_muted));
        }
    }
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
    egui::Frame::new().fill(t.prompt_fill).corner_radius(t.card_radius / 2).inner_margin(t.control_gap).show(&mut child, |ui| {
        let width = ui.available_width();
        if let Some(generate::Partial { stopped: Some(why), .. }) = partial {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(why).color(t.text_muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(generate::DISCARD).on_hover_text("Let this partial answer go").clicked() {
                        intents.push(Intent::DiscardPartial);
                    }
                    if ui.button(generate::KEEP).on_hover_text("Add this partial answer to the card's results").clicked() {
                        intents.push(Intent::KeepPartial);
                    }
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
                ui.add(egui::Label::new(egui::RichText::new(text).color(color)).selectable(true).wrap());
            },
        );
        // A long answer scrolls first; the canvas pans by what is left (#413).
        crate::scroll_chain::take(ui, wheel.contains_pointer(), &out, [false, true]);
    });
}
