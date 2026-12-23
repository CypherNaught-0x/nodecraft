//! Where what a card opens goes: over the row that opens it if there is room, else under it (or the other
//! way round), else beside the card. It stays inside the free canvas, clear of the zoom pill in its corner,
//! and leaves the row, with the price of the run, in sight.
use crate::theme::Tokens;
use egui::{Pos2, Rect, RectAlign, Vec2};

/// The least worth showing of something that scrolls.
const LEAST: f32 = 80.0;

/// A place for something at most `height` tall, which `align` puts against `anchor`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Place {
    pub anchor: Rect,
    pub align: RectAlign,
    pub height: f32,
}

/// What a popover goes by, all of it on screen.
pub(super) struct Around {
    /// What is free of the bars.
    pub free: Rect,
    /// What stands at the bottom of that, if anything does: the zoom pill with the map.
    pub taken: Option<Rect>,
    pub card: Rect,
    pub row: Rect,
    /// Where it would begin.
    pub left: f32,
    /// Under the row is better than over it.
    pub hangs: bool,
}

impl Around {
    /// The place for something of this `size`, or to find out how tall it is.
    pub fn place(&self, width: f32, size: Option<Vec2>, t: &Tokens) -> Place {
        let gap = t.space_s;
        let Self { free, taken, card, row, hangs, .. } = *self;
        let free = free.shrink(gap);
        // How far down it may reach where it begins at `x`. It goes by that alone, so that it stays put once
        // it scrolls.
        let bottom = |x: f32| {
            let above = taken.filter(|taken| x < taken.right() + gap && x + width > taken.left() - gap).map(|taken| taken.top() - gap);
            above.filter(|above| *above >= free.top() + LEAST).map_or(free.bottom(), |above| above.min(free.bottom()))
        };
        let left = self.left.min(free.right() - width).max(free.left());
        let foot = bottom(left);
        let at = |y: f32| Rect::from_min_size(Pos2::new(left, y), Vec2::ZERO);
        let end = (row.top() - gap).min(foot);
        let over = Place { anchor: at(end), align: RectAlign::TOP_START, height: end - free.top() };
        let start = (row.bottom() + gap).max(free.top());
        let under = Place { anchor: at(start), align: RectAlign::BOTTOM_START, height: foot - start };
        let [first, second] = if hangs { [under, over] } else { [over, under] };
        let Some(height) = size.map(|size| size.y) else { return Place { height: (foot - free.top()).max(0.0), ..first } };
        if let Some(fits) = [first, second].into_iter().find(|place| height <= place.height) {
            return fits;
        }
        let beside = |edge: f32, from: f32, align: RectAlign| {
            let foot = bottom(from);
            let top = card.top().min(foot - height).max(free.top());
            Place { anchor: Rect::from_min_size(Pos2::new(edge, top), Vec2::ZERO), align, height: foot - free.top() }
        };
        let (right, left_edge) = (card.right() + gap, card.left() - gap);
        let roomier = if second.height > first.height { second } else { first };
        // Beside the card only for more room than that: the same size again is then the same place again.
        let sides = [
            (right + width <= free.right()).then(|| beside(right, right, RectAlign::RIGHT_START)),
            (left_edge - width >= free.left()).then(|| beside(left_edge, left_edge - width, RectAlign::LEFT_START)),
        ];
        if let Some(side) = sides.into_iter().flatten().find(|side| free.height() >= LEAST && side.height > roomier.height) {
            return side;
        }
        if roomier.height >= LEAST {
            return roomier;
        }
        // In a window this small something has to be covered.
        Place { anchor: at(free.top()), align: RectAlign::BOTTOM_START, height: (foot - free.top()).max(0.0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::DARK;

    const FREE: Rect = Rect { min: Pos2::new(0.0, 50.0), max: Pos2::new(1200.0, 900.0) };

    fn around(free: Rect, card: Rect, row: Rect) -> Around {
        Around { free, taken: None, card, row, left: 0.0, hangs: false }
    }

    /// A card whose footer is at its foot, and where something this tall goes beside it.
    fn put(free: Rect, card: Rect, size: Vec2) -> (Rect, Rect, Place) {
        let row = Rect::from_min_max(Pos2::new(card.left() + 16.0, card.bottom() - 48.0), Pos2::new(card.right() - 16.0, card.bottom() - 16.0));
        let place = Around { left: row.left() + 100.0, ..around(free, card, row) }.place(size.x, Some(size), &DARK);
        let shown = Vec2::new(size.x, size.y.min(place.height));
        (place.align.align_rect(&place.anchor, shown, 0.0), row, place)
    }

    #[test]
    fn it_never_covers_the_price_while_a_side_has_room() {
        let size = Vec2::new(336.0, 300.0);
        let card = Rect::from_min_size(Pos2::new(400.0, 400.0), Vec2::new(320.0, 360.0));
        let (over, row, _) = put(FREE, card, size);
        assert!(over.bottom() <= row.top() && FREE.contains_rect(over), "{over:?}");
        let (under, row, _) = put(FREE, card.translate(Vec2::new(0.0, -360.0)), size);
        assert!(under.top() >= row.bottom() && FREE.contains_rect(under), "{under:?}");
        // Neither above nor below: 640 by 400, with the bar.
        let low = Rect::from_min_max(Pos2::new(0.0, 50.0), Pos2::new(740.0, 400.0));
        for x in [20.0, 380.0] {
            let card = Rect::from_min_size(Pos2::new(x, 40.0), Vec2::new(320.0, 330.0));
            let (beside, _, _) = put(low, card, size);
            assert!(!beside.intersects(card) && low.contains_rect(beside), "{beside:?} {card:?}");
        }
        // Nor beside: as much of it as there is room for, over the row.
        let narrow = Rect::from_min_max(Pos2::new(0.0, 50.0), Pos2::new(400.0, 400.0));
        let card = Rect::from_min_size(Pos2::new(40.0, 40.0), Vec2::new(320.0, 330.0));
        let (part, row, place) = put(narrow, card, size);
        assert!(place.height < size.y && place.height >= LEAST);
        assert!(part.bottom() <= row.top() && narrow.contains_rect(part), "{part:?}");
        // And in a window as large as a card it stays in the window.
        let tiny = Rect::from_min_max(Pos2::new(0.0, 50.0), Pos2::new(320.0, 200.0));
        let (all, _, _) = put(tiny, Rect::from_min_size(Pos2::new(0.0, 0.0), Vec2::new(320.0, 150.0)), Vec2::new(300.0, 300.0));
        assert!(tiny.contains_rect(all), "{all:?}");
    }

    #[test]
    fn it_stays_where_it_is_once_it_scrolls() {
        for height in [200.0, 330.0, 700.0] {
            for y in [60.0, 300.0, 700.0] {
                let card = Rect::from_min_size(Pos2::new(60.0, y), Vec2::new(320.0, 200.0));
                let free = FREE.with_max_x(420.0);
                let (shown, _, place) = put(free, card, Vec2::new(336.0, height));
                assert_eq!(put(free, card, shown.size()).2, place, "{height} {y}");
            }
        }
    }

    #[test]
    fn nothing_a_window_can_be_breaks_it() {
        for free in [Rect::NOTHING, Rect::ZERO, Rect::EVERYTHING, Rect::from_min_max(Pos2::new(10.0, 10.0), Pos2::new(5.0, 5.0))] {
            let place = around(free, Rect::ZERO, Rect::ZERO).place(300.0, Some(Vec2::splat(300.0)), &DARK);
            assert!(place.height >= 0.0, "{free:?}: {place:?}");
            assert!(around(free, Rect::ZERO, Rect::ZERO).place(300.0, None, &DARK).height >= 0.0);
        }
    }

    #[test]
    fn it_keeps_clear_of_the_zoom_pill_and_stays_put_there() {
        // 640 by 400 with a map as well, and with the pill alone.
        let free = Rect::from_min_max(Pos2::new(56.0, 52.0), Pos2::new(640.0, 400.0));
        for taken in
            [Rect::from_min_max(Pos2::new(460.0, 356.0), Pos2::new(632.0, 392.0)), Rect::from_min_max(Pos2::new(424.0, 220.0), Pos2::new(632.0, 392.0))]
        {
            for hangs in [false, true] {
                for x in [-100.0, 80.0, 250.0, 420.0, 600.0] {
                    for y in [-200.0, 60.0, 200.0, 340.0] {
                        for height in [60.0, 160.0, 500.0] {
                            let card = Rect::from_min_size(Pos2::new(x, y), Vec2::new(320.0, 300.0));
                            let row = Rect::from_min_size(Pos2::new(x + 8.0, y + 252.0), Vec2::new(304.0, 32.0));
                            let around = Around { taken: Some(taken), left: x + 60.0, hangs, ..around(free, card, row) };
                            let width = 200.0;
                            let place = around.place(width, Some(Vec2::new(width, height)), &DARK);
                            let size = Vec2::new(width, height.min(place.height));
                            let shown = place.align.align_rect(&place.anchor, size, 0.0);
                            assert!(free.contains_rect(shown) && !shown.intersects(taken), "{card:?} {hangs} {height}: {shown:?}");
                            assert_eq!(around.place(width, Some(size), &DARK), place, "{card:?} {hangs} {height}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn what_hangs_from_a_row_is_over_it_only_without_room_below() {
        let card = Rect::from_min_size(Pos2::new(400.0, 400.0), Vec2::new(320.0, 360.0));
        let row = Rect::from_min_size(Pos2::new(408.0, 600.0), Vec2::new(304.0, 24.0));
        let place = |row: Rect| Around { hangs: true, ..around(FREE, card, row) }.place(304.0, Some(Vec2::new(304.0, 60.0)), &DARK).align;
        assert_eq!(place(row), RectAlign::BOTTOM_START);
        assert_eq!(place(row.translate(Vec2::new(0.0, 250.0))), RectAlign::TOP_START);
    }
}
