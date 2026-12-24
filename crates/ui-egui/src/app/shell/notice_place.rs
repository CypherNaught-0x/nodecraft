//! Where notices are: at the bottom centre, in the widest part of the window's bottom that nothing
//! else has. What goes on for a while (reading files, a split, an update) stands above them.
use crate::theme::Tokens;
use egui::{Context, Id, InnerResponse, Pos2, Rect, Ui, Vec2};

/// Narrower than this its words would take a line each.
const NARROWEST: f32 = 220.0;

/// What there is to keep clear of.
pub(in crate::app) struct Ground {
    pub viewport: Rect,
    /// Between a notice and the window's edge.
    pub margin: f32,
    /// The middle of the canvas, which is where notices go if they can.
    pub center: f32,
    /// What stays where it is.
    pub fixed: Vec<Rect>,
    /// The cards the notices are about, which are worth seeing too, if there is room beside them.
    pub about: Vec<Rect>,
    /// The button or tools at the left, which a stack below the panels has to stand beside.
    pub left: Option<Rect>,
    /// How much of the window's bottom panels give up at most.
    pub strip: f32,
    /// What ends above the strip when notices take one.
    pub panels: Vec<Rect>,
}

/// Where the stack goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct Place {
    /// The middle of its bottom edge.
    pub foot: Pos2,
    /// How wide what it holds may be.
    pub width: f32,
    /// How tall what it holds may be, where it stands below an open panel.
    pub height: Option<f32>,
}

/// Round what a notice holds, at both sides.
pub(in crate::app) fn inside(t: &Tokens) -> f32 {
    2.0 * t.space_m
}

impl Ground {
    /// Beside everything that reaches down to a stack `tall` high, or `None` where that leaves no room.
    /// Panels end above a `strip` while there is one; they would reach lower without it.
    pub fn beside(&self, tall: f32, strip: f32, t: &Tokens) -> Option<Place> {
        self.clear_of(&self.about, tall, strip, t).or_else(|| self.clear_of(&[], tall, strip, t))
    }

    fn clear_of(&self, about: &[Rect], tall: f32, strip: f32, t: &Tokens) -> Option<Place> {
        let top = self.viewport.bottom() - self.margin - tall - t.space_s;
        let panels = self.panels.iter().filter(|panel| panel.bottom() > top - strip);
        let fixed = self.fixed.iter().chain(&self.left).chain(about).filter(|piece| piece.bottom() > top);
        let mut taken: Vec<_> = panels.chain(fixed).filter(|rect| rect.is_positive()).map(|rect| (rect.left() - t.space_s, rect.right() + t.space_s)).collect();
        let (start, end) = (self.viewport.left() + self.margin, self.viewport.right() - self.margin);
        let (mut from, mut best) = (start, (start, start));
        taken.push((end, end));
        // From the left; there are a few at most.
        while let Some((next, _)) = taken.iter().enumerate().min_by(|a, b| a.1.0.total_cmp(&b.1.0)) {
            let (left, right) = taken.swap_remove(next);
            let to = left.min(end);
            if to - from > best.1 - best.0 {
                best = (from, to);
            }
            from = from.max(right);
        }
        let width = (best.1 - best.0).min(t.notice_width) - inside(t);
        (width >= NARROWEST).then(|| self.place(best, width, None, t))
    }

    /// Along the bottom, below the panels.
    pub fn below(&self, height: f32, t: &Tokens) -> Place {
        let top = self.viewport.bottom() - self.margin - height;
        let left = self.left.filter(|left| left.bottom() > top).map_or(self.viewport.left() + self.margin, |left| left.right() + t.space_s);
        let right = (self.viewport.right() - self.margin).max(left);
        self.place((left, right), (right - left - inside(t)).max(0.0), Some(height), t)
    }

    /// As near the middle as `gap` allows.
    fn place(&self, gap: (f32, f32), width: f32, height: Option<f32>, t: &Tokens) -> Place {
        let half = (width + inside(t)) / 2.0;
        let x = self.center.min(gap.1 - half).max(gap.0 + half);
        Place { foot: Pos2::new(x, self.viewport.bottom() - self.margin), width, height }
    }
}

/// Where the next thing above the notices goes, and what stands there already.
#[derive(Clone, Default)]
struct Above {
    place: Option<Place>,
    /// There are notices below it.
    notices: bool,
    /// In the order they came, with the pass they were last drawn in and how much room they take.
    shown: Vec<(Id, u64, f32)>,
}

fn above_id() -> Id {
    Id::new("nodecraft.notices.above")
}

/// How much what stands above the notices takes.
pub(in crate::app) fn height_above(ctx: &Context) -> f32 {
    let now = ctx.cumulative_pass_nr();
    let above = ctx.data(|data| data.get_temp::<Above>(above_id())).unwrap_or_default();
    above.shown.iter().filter(|(_, pass, _)| pass.saturating_add(1) >= now).map(|(_, _, height)| height).sum()
}

/// Says where the notices ended up, if there are any, for what stands above them.
pub(in crate::app) fn publish(ctx: &Context, place: Place, notices: bool) {
    ctx.data_mut(|data| {
        let above = data.get_temp_mut_or_default::<Above>(above_id());
        (above.place, above.notices) = (Some(place), notices);
    });
}

/// Where all that stands at the window's bottom begins, for what would rather not lie below it.
pub(in crate::app) fn top(ctx: &Context) -> Option<f32> {
    let height = height_above(ctx);
    let above = ctx.data(|data| data.get_temp::<Above>(above_id())).unwrap_or_default();
    above.place.filter(|_| above.notices || height > 0.0).map(|place| place.foot.y - height)
}

/// Shows something that goes on for a while above the notices. `add` is told how wide it may be.
pub(in crate::app) fn above<R>(ctx: &Context, id: Id, t: &Tokens, add: impl FnOnce(&mut Ui, f32) -> R) -> InnerResponse<R> {
    let now = ctx.cumulative_pass_nr();
    let above = ctx.data(|data| data.get_temp::<Above>(above_id())).unwrap_or_default();
    let screen = ctx.content_rect();
    let place = above.place.unwrap_or_else(|| Place {
        foot: screen.center_bottom() - Vec2::new(0.0, t.navigation_margin),
        width: (screen.width() - 2.0 * t.navigation_margin).clamp(0.0, t.notice_width) - inside(t),
        height: None,
    });
    let mut shown = above.shown;
    shown.retain(|(_, pass, _)| pass.saturating_add(1) >= now);
    let below: f32 = shown.iter().take_while(|(other, _, _)| *other != id).map(|(_, _, height)| height).sum();
    let width = place.width.max(t.control_height);
    let area = egui::Area::new(id)
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(place.foot - Vec2::new(0.0, below))
        .show(ctx, |ui| add(ui, width));
    let height = area.response.rect.height() + t.space_s;
    match shown.iter_mut().find(|(other, _, _)| *other == id) {
        Some(entry) => {
            if (entry.2 - height).abs() > 0.5 {
                ctx.request_repaint();
            }
            (entry.1, entry.2) = (now, height);
        }
        None => {
            shown.push((id, now, height));
            ctx.request_repaint();
        }
    }
    ctx.data_mut(|data| data.get_temp_mut_or_default::<Above>(above_id()).shown = shown);
    area
}

#[cfg(test)]
#[path = "notice_place_tests.rs"]
mod tests;
