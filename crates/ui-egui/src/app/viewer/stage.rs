//! Where a picture stands in the place it is shown in: how large, which part of it, and how the
//! pointer moves it. All of it is worked out in screen pixels, so that at 1:1 one pixel of the
//! picture is one of the screen.
use crate::canvas::scroll_to_view_change;
use crate::loupe::Shown;
use egui::{Color32, Painter, Pos2, Rect, TextureId, Vec2};
use nodecraft_engine::settings::CanvasSettings;

/// The closest one can look, unless a tiny picture fills the place at more.
const MAX_ZOOM: f32 = 16.0;

/// How large, and which part of the picture is in the middle. Two pictures compared share it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct View {
    /// Screen pixels for one of the picture. `None`: as large as fits, whatever the window's size.
    pub zoom: Option<f32>,
    /// What stands in the middle, from 0 to 1 across the picture.
    middle: Vec2,
}

impl Default for View {
    fn default() -> Self {
        Self { zoom: None, middle: Vec2::splat(0.5) }
    }
}

/// A place on the screen and the size of the picture shown in it, both in pixels.
#[derive(Clone, Copy, Debug)]
pub(super) struct Stage {
    pub place: Rect,
    pub frame: [u32; 2],
    /// Pixels in a point.
    pub scale: f32,
}

impl Stage {
    fn frame(&self) -> Vec2 {
        Vec2::new(self.frame[0].max(1) as f32, self.frame[1].max(1) as f32)
    }

    fn size(&self) -> Vec2 {
        (self.place.size() * self.scale).max(Vec2::splat(1.0))
    }

    pub(super) fn fit(&self) -> f32 {
        let (room, frame) = (self.size(), self.frame());
        (room.x / frame.x).min(room.y / frame.y).max(1e-6)
    }

    /// The least and the most one can zoom to.
    pub(super) fn range(&self) -> [f32; 2] {
        let fit = self.fit();
        [fit.min(1.0), fit.max(MAX_ZOOM)]
    }
}

impl View {
    pub(super) fn zoom(&self, stage: &Stage) -> f32 {
        let [least, most] = stage.range();
        self.zoom.filter(|zoom| zoom.is_finite()).map_or(stage.fit(), |zoom| zoom.clamp(least, most))
    }

    /// No blank strip on one side while there is more of the picture on the other.
    fn settled(&self, stage: &Stage, zoom: f32) -> Vec2 {
        let (room, size) = (stage.size(), stage.frame() * zoom);
        let side = |middle: f32, room: f32, size: f32| {
            if size <= room || !middle.is_finite() {
                return 0.5;
            }
            let half = room / size / 2.0;
            middle.clamp(half, 1.0 - half)
        };
        Vec2::new(side(self.middle.x, room.x, size.x), side(self.middle.y, room.y, size.y))
    }

    /// Where all of the picture is on the screen, its corner on a whole pixel.
    pub(super) fn rect(&self, stage: &Stage) -> Rect {
        let zoom = self.zoom(stage);
        let size = stage.frame() * zoom;
        let from = stage.place.center().to_vec2() * stage.scale - self.settled(stage, zoom) * size;
        Rect::from_min_size((from.round() / stage.scale).to_pos2(), size / stage.scale)
    }

    /// Zooms to `zoom` round `at`, a point on the screen that keeps what it shows.
    pub(super) fn zoom_to(&mut self, stage: &Stage, zoom: f32, at: Pos2) {
        if !(zoom.is_finite() && at.is_finite()) {
            return;
        }
        let [least, most] = stage.range();
        let before = self.zoom(stage);
        let next = zoom.clamp(least, most);
        let from = (at - stage.place.center()) * stage.scale / stage.frame();
        self.middle = self.settled(stage, before) + from / before - from / next;
        self.middle = self.settled(stage, next);
        // As large as fits again: it stays so when the window changes.
        self.zoom = ((next / stage.fit() - 1.0).abs() > 0.005).then_some(next);
    }

    /// One pixel of the picture for one of the screen, which it stays also where that is about as large as fits.
    pub(super) fn own(&mut self, stage: &Stage, at: Pos2) {
        self.zoom_to(stage, 1.0, at);
        self.zoom = Some(1.0);
    }

    /// Moves the picture `by` points; returns those there was room for.
    pub(super) fn pan(&mut self, stage: &Stage, by: Vec2) -> Vec2 {
        if !by.is_finite() {
            return Vec2::ZERO;
        }
        let zoom = self.zoom(stage);
        let size = stage.frame() * zoom / stage.scale;
        let before = self.settled(stage, zoom);
        self.middle = before - by / size;
        self.middle = self.settled(stage, zoom);
        (before - self.middle) * size
    }

    /// What the wheel, two fingers or a pinch do at `at`, the way they do on the canvas. Returns what
    /// is left of the scroll for what the picture stands in.
    pub(super) fn scroll(&mut self, stage: &Stage, scroll: Vec2, pinch: f32, at: Pos2, prefs: &CanvasSettings) -> Vec2 {
        let (zoom, pan) = scroll_to_view_change(scroll, pinch, prefs);
        if zoom != 1.0 {
            self.zoom_to(stage, self.zoom(stage) * zoom, at);
        }
        let left = pan - self.pan(stage, pan);
        Vec2::new(if left.x.abs() < 0.01 { 0.0 } else { left.x }, if left.y.abs() < 0.01 { 0.0 } else { left.y })
    }
}

/// Draws what there is of a picture that is at `rect` altogether. `small` is a small copy of it and
/// where that stands in the frame, for as long as there is nothing better. What can be seen through
/// is drawn once: never one copy over another.
pub(super) fn paint(painter: &Painter, rect: Rect, frame: [u32; 2], shown: &Shown, small: Option<(TextureId, Rect)>) {
    let all = Rect::from_min_size(Pos2::ZERO, Vec2::new(frame[0].max(1) as f32, frame[1].max(1) as f32));
    let on = |part: Rect| Rect::from_min_max(rect.lerp_inside((part.min - all.min) / all.size()), rect.lerp_inside((part.max - all.min) / all.size()));
    let full = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    let whole = match shown.whole {
        Ok(Some(texture)) => Some((texture, all)),
        _ => small,
    };
    let part = shown.part.map(|(texture, part)| {
        painter.image(texture, on(part), full, Color32::WHITE);
        part.intersect(all)
    });
    let Some((texture, stands)) = whole else { return };
    let around = match part {
        None => [stands, Rect::NOTHING, Rect::NOTHING, Rect::NOTHING],
        Some(part) => [
            all.with_max_y(part.top()),
            all.with_min_y(part.bottom()),
            Rect::from_x_y_ranges(all.left()..=part.left(), part.y_range()),
            Rect::from_x_y_ranges(part.right()..=all.right(), part.y_range()),
        ],
    };
    for strip in around {
        let strip = strip.intersect(stands);
        if strip.is_positive() {
            let uv = Rect::from_min_max(((strip.min - stands.min) / stands.size()).to_pos2(), ((strip.max - stands.min) / stands.size()).to_pos2());
            painter.image(texture, on(strip), uv, Color32::WHITE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stage(frame: [u32; 2]) -> Stage {
        Stage { place: Rect::from_min_size(Pos2::new(100.0, 50.0), Vec2::new(400.0, 300.0)), frame, scale: 2.0 }
    }

    /// What of the picture, in its pixels, is at `at`.
    fn under(view: &View, stage: &Stage, at: Pos2) -> Vec2 {
        let rect = view.rect(stage);
        (at - rect.min) / rect.size() * stage.frame()
    }

    #[test]
    fn a_zoom_keeps_what_is_under_the_pointer() {
        let (stage, mut view) = (stage([4000, 2000]), View::default());
        assert_eq!((view.zoom(&stage), view.rect(&stage).size()), (0.2, Vec2::new(400.0, 200.0)));
        let at = Pos2::new(180.0, 190.0);
        let before = under(&view, &stage, at);
        for zoom in [0.5, 1.0, 3.7, 16.0, 2.0] {
            view.zoom_to(&stage, zoom, at);
            assert_eq!(view.zoom(&stage), zoom);
            assert!((under(&view, &stage, at) - before).length() < 1.0, "at {zoom}: {before:?}");
        }
        view.zoom_to(&stage, 0.01, at);
        assert_eq!((view.zoom, view.rect(&stage).center()), (None, stage.place.center()), "all of it again");
        for bad in [f32::NAN, f32::INFINITY, -1.0, 0.0] {
            view.zoom_to(&stage, bad, at);
            view.zoom_to(&stage, 2.0, Pos2::new(bad, 0.0));
            assert!(view.rect(&stage).is_finite());
        }
    }

    #[test]
    fn a_picture_moves_as_far_as_there_is_more_of_it() {
        let (stage, mut view) = (stage([4000, 2000]), View::default());
        assert_eq!(view.pan(&stage, Vec2::new(30.0, 30.0)), Vec2::ZERO, "all of it is in sight");
        view.zoom_to(&stage, 1.0, stage.place.center());
        let moved = view.pan(&stage, Vec2::new(30.0, -20.0));
        assert!((moved - Vec2::new(30.0, -20.0)).length() < 0.01, "{moved:?}");
        view.pan(&stage, Vec2::splat(1e9));
        assert_eq!(view.rect(&stage).min, stage.place.min, "its corner is in the corner");
        let prefs = CanvasSettings::default();
        let left = view.scroll(&stage, Vec2::new(0.0, 25.0), 1.0, stage.place.center(), &prefs);
        assert_eq!(left, Vec2::new(0.0, 25.0), "what it has no use for goes on to the panel");
        view.pan(&stage, Vec2::splat(f32::NAN));
        assert!(view.rect(&stage).is_finite());
    }

    #[test]
    fn a_small_picture_fills_the_place_and_goes_down_to_its_own_size() {
        let (stage, mut view) = (stage([10, 10]), View::default());
        assert_eq!((view.zoom(&stage), stage.range()), (60.0, [1.0, 60.0]));
        view.zoom_to(&stage, 1.0, stage.place.min);
        assert_eq!(view.rect(&stage).size(), Vec2::splat(5.0));
    }

    #[test]
    fn one_to_one_is_exact_where_the_picture_almost_fits() {
        let (stage, mut view) = (stage([802, 500]), View::default());
        assert!((0.996..0.999).contains(&view.zoom(&stage)));
        view.own(&stage, stage.place.center());
        assert_eq!((view.zoom, view.rect(&stage).size()), (Some(1.0), Vec2::new(401.0, 250.0)));
        view.zoom_to(&stage, stage.fit(), stage.place.center());
        assert_eq!(view.zoom, None);
    }
}
