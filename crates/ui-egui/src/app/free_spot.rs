//! Where a card goes when it is added from a button rather than at the pointer: as near the middle
//! of the view as there is room, never on top of what is already there.
use super::*;

/// How many steps out from the middle are tried before going past everything on the canvas.
const RINGS: i16 = 12;

/// The centre for a `size` rectangle nearest `wanted` that keeps `gap` from every rect in `taken`:
/// `wanted` itself, or steps of its own size away, to the right and below before left and above. A
/// spot inside `view` beats a nearer one outside it. With no room within reach, past the right of everything.
pub(super) fn nearest(wanted: Pos2, size: Vec2, gap: f32, taken: &[Rect], view: Rect) -> Pos2 {
    let free = |centre: Pos2| {
        let spot = Rect::from_center_size(centre, size).expand(gap * 0.5);
        !taken.iter().any(|rect| rect.intersects(spot))
    };
    if free(wanted) {
        return wanted;
    }
    let step = size + Vec2::splat(gap);
    let mut outside = None;
    for ring in 1..=RINGS {
        let away = |(x, y): (i16, i16)| (Vec2::new(f32::from(x), f32::from(y)) * step).length_sq();
        let centre = |(x, y): (i16, i16)| wanted + Vec2::new(f32::from(x) * step.x, f32::from(y) * step.y);
        // The first of the ring's free spots, among those in view or the others.
        let first = |seen: bool| {
            let cells = (-ring..=ring).flat_map(|x| (-ring..=ring).map(move |y| (x, y))).filter(|(x, y)| x.abs().max(y.abs()) == ring);
            let fits = |cell: &(i16, i16)| {
                let centre = centre(*cell);
                centre.is_finite() && view.contains_rect(Rect::from_center_size(centre, size)) == seen && free(centre)
            };
            let order = |a: &(i16, i16), b: &(i16, i16)| (a.0 < 0 || a.1 < 0).cmp(&(b.0 < 0 || b.1 < 0)).then_with(|| away(*a).total_cmp(&away(*b)));
            cells.filter(fits).min_by(order).map(centre)
        };
        if let Some(seen) = first(true) {
            return seen;
        }
        outside = outside.or_else(|| first(false));
        // Nothing further out is in view once a whole ring of free spots is past it.
        if outside.is_some() && step.x * f32::from(ring) > view.width() && step.y * f32::from(ring) > view.height() {
            break;
        }
    }
    outside.unwrap_or_else(|| {
        let right = taken.iter().map(|rect| rect.right()).fold(wanted.x, f32::max);
        Pos2::new(right + gap + size.x * 0.5, wanted.y)
    })
}

impl NodeCraftApp {
    /// The centre of the free spot nearest `wanted` for a card (or a grid of them) of `size`.
    pub(super) fn free_spot(&mut self, wanted: Pos2, size: Vec2) -> Pos2 {
        self.navigation.geometry.refresh(&mut self.session, self.canvas, self.theme);
        let t = self.theme.tokens();
        let area = self.usable_canvas(t);
        let view = Rect::from_min_max(self.view.to_world(self.viewport.min, area.min), self.view.to_world(self.viewport.min, area.max));
        let taken: Vec<Rect> = self.navigation.geometry.rects.values().copied().collect();
        nearest(wanted, size, t.layout_gap, &taken, view)
    }

    /// [`Self::free_spot`] near the middle of the view, as a top-left corner.
    pub(super) fn free_corner(&mut self, size: Vec2) -> Result<Pos2, Error> {
        let centre = self.browse_centre(self.theme.tokens())?;
        Ok(self.free_spot(centre, size) - size * 0.5)
    }

    /// Moves the view just enough to show the cards added at `added`, if any of them is outside it.
    pub(super) fn bring_into_view(&mut self, added: &[NodeId]) {
        self.bring_into_view_with(added, 0.0);
    }

    /// The same for a card that is about to get its result, with the room under it that a picture takes.
    pub(super) fn bring_into_view_before_its_result(&mut self, added: NodeId) {
        // As tall as a phone holds one.
        self.bring_into_view_with(&[added], self.theme.tokens().card_width * 4.0 / 3.0);
    }

    fn bring_into_view_with(&mut self, added: &[NodeId], below: f32) {
        self.navigation.geometry.refresh(&mut self.session, self.canvas, self.theme);
        let t = self.theme.tokens();
        let rects = &self.navigation.geometry.rects;
        let Some(cards) = added.iter().filter_map(|id| rects.get(id)).map(|rect| crate::navigation::decorated(*rect, t)).reduce(|a, b| a.union(b)) else {
            return;
        };
        let cards = Rect::from_min_max(cards.min, cards.max + Vec2::new(0.0, below));
        let area = self.usable_canvas(t);
        let shown = self.view.rect_to_screen(self.viewport.min, cards);
        if !canvas::valid_rect(area) || !canvas::valid_rect(shown) {
            return;
        }
        // Too big for the view: its top-left corner is what matters.
        let along = |low: f32, high: f32, least: f32, most: f32| if low < least || high - low > most - least { least - low } else { (most - high).min(0.0) };
        let by = Vec2::new(along(shown.left(), shown.right(), area.left(), area.right()), along(shown.top(), shown.bottom(), area.top(), area.bottom()));
        if by != Vec2::ZERO {
            self.view.pan_by(by);
            self.centred = true;
        }
    }
}

/// Checks that `card`, just placed from a panel, is centred at `wanted` if that was clear, and
/// otherwise beside what is there: it touches no other card and is in view.
#[cfg(test)]
pub(super) fn assert_placed(app: &NodeCraftApp, card: &nodecraft_graph::Node, wanted: Pos2) {
    let t = app.theme.tokens();
    let rect = payload_rect(&app.session, app.canvas, card, t);
    let canvas = app.session.document().canvases().get(&app.canvas).unwrap();
    let others: Vec<Rect> = canvas.nodes().values().filter(|node| node.id != card.id).map(|node| payload_rect(&app.session, app.canvas, node, t)).collect();
    assert!(others.iter().all(|other| !other.intersects(rect)), "{rect:?} covers one of {others:?}");
    let there = Rect::from_center_size(wanted, rect.size()).expand(t.layout_gap * 0.5);
    if !others.iter().any(|other| other.intersects(there)) {
        assert!((rect.center() - wanted).length() < 0.01, "the middle was clear: {rect:?} {wanted:?}");
    }
    let shown = app.view.rect_to_screen(app.viewport.min, rect);
    assert!(app.viewport.contains(shown.min), "in view: {shown:?} {:?}", app.viewport);
}

/// Checks that the card `added` is in view: all of it where it fits, else from its top-left corner.
#[cfg(test)]
pub(super) fn assert_in_view(app: &NodeCraftApp, added: NodeId, when: &str) {
    let t = app.theme.tokens();
    let card = &app.session.document().canvases().get(&app.canvas).unwrap().nodes()[&added];
    let shown = app.view.rect_to_screen(app.viewport.min, crate::navigation::decorated(payload_rect(&app.session, app.canvas, card, t), t));
    let area = app.usable_canvas(t).expand(0.5);
    assert!(area.contains(shown.min), "{when}: {shown:?} starts outside {area:?}");
    assert!(shown.width() > area.width() || shown.right() <= area.right(), "{when}: {shown:?} runs out of {area:?}");
    assert!(shown.height() > area.height() || shown.bottom() <= area.bottom(), "{when}: {shown:?} runs out of {area:?}");
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Vec2 = Vec2::new(60.0, 100.0);
    const GAP: f32 = 20.0;

    fn view() -> Rect {
        Rect::from_center_size(Pos2::ZERO, Vec2::new(1000.0, 800.0))
    }

    #[test]
    fn cards_added_one_after_another_never_touch_and_stay_near_the_middle() {
        let mut taken: Vec<Rect> = Vec::new();
        for _ in 0..200 {
            let spot = Rect::from_center_size(nearest(Pos2::ZERO, SIZE, GAP, &taken, view()), SIZE);
            assert!(taken.iter().all(|rect| !rect.intersects(spot)), "{spot:?}");
            taken.push(spot);
        }
        assert_eq!(taken[0].center(), Pos2::ZERO);
        assert_eq!(taken[1].center(), Pos2::new(80.0, 0.0), "to the right first");
        assert_eq!(taken[2].center(), Pos2::new(0.0, 120.0), "then below");
        assert!(taken[..49].iter().all(|rect| view().contains_rect(*rect)), "the view fills up before anything goes outside it");
    }

    #[test]
    fn with_no_room_within_reach_it_goes_past_everything() {
        let taken = [Rect::from_center_size(Pos2::ZERO, Vec2::splat(100_000.0))];
        let spot = Rect::from_center_size(nearest(Pos2::ZERO, SIZE, GAP, &taken, view()), SIZE);
        assert!(!spot.intersects(taken[0]), "{spot:?}");
    }
}
