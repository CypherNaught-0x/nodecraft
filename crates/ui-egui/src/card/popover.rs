//! Where what a card's footer opens goes: over the row that opens it if there is room, else under it, else
//! beside the card. It stays inside the canvas and leaves the row, with the price of the run, in sight.
use crate::theme::Tokens;
use egui::{Pos2, Rect, RectAlign, Vec2};

/// The least worth showing of something that scrolls.
const LEAST: f32 = 96.0;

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
    pub card: Rect,
    pub row: Rect,
    /// Where it would begin.
    pub left: f32,
}

impl Around {
    /// The place for something of this `size`, or to find out how tall it is.
    pub fn place(&self, width: f32, size: Option<Vec2>, t: &Tokens) -> Place {
        let gap = t.space_s;
        let Self { free, card, row, left } = *self;
        let free = free.shrink(gap);
        let left = left.min(free.right() - width).max(free.left());
        let at = |y: f32| Rect::from_min_size(Pos2::new(left, y), Vec2::ZERO);
        let over = Place { anchor: at(row.top() - gap), align: RectAlign::TOP_START, height: row.top() - gap - free.top() };
        let under = Place { anchor: at(row.bottom() + gap), align: RectAlign::BOTTOM_START, height: free.bottom() - row.bottom() - gap };
        let Some(height) = size.map(|size| size.y) else { return Place { height: free.height().max(0.0), ..over } };
        if let Some(fits) = [over, under].into_iter().find(|place| height <= place.height) {
            return fits;
        }
        let beside = |edge: f32, align: RectAlign| {
            let top = card.top().min(free.bottom() - height).max(free.top());
            Place { anchor: Rect::from_min_size(Pos2::new(edge, top), Vec2::ZERO), align, height: free.height() }
        };
        if free.height() >= LEAST && card.right() + gap + width <= free.right() {
            return beside(card.right() + gap, RectAlign::RIGHT_START);
        }
        if free.height() >= LEAST && card.left() - gap - width >= free.left() {
            return beside(card.left() - gap, RectAlign::LEFT_START);
        }
        let roomier = if under.height > over.height { under } else { over };
        if roomier.height >= LEAST {
            return roomier;
        }
        // In a window this small something has to be covered.
        Place { anchor: at(free.top()), align: RectAlign::BOTTOM_START, height: free.height().max(0.0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::DARK;

    const FREE: Rect = Rect { min: Pos2::new(0.0, 50.0), max: Pos2::new(1200.0, 900.0) };

    /// A card whose footer is at its foot, and where something this tall goes beside it.
    fn put(free: Rect, card: Rect, size: Vec2) -> (Rect, Rect, Place) {
        let row = Rect::from_min_max(Pos2::new(card.left() + 16.0, card.bottom() - 48.0), Pos2::new(card.right() - 16.0, card.bottom() - 16.0));
        let place = Around { free, card, row, left: row.left() + 100.0 }.place(size.x, Some(size), &DARK);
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
            let place = Around { free, card: Rect::ZERO, row: Rect::ZERO, left: 0.0 }.place(300.0, Some(Vec2::splat(300.0)), &DARK);
            assert!(!(place.height < 0.0), "{free:?}: {place:?}");
            assert!(!(Around { free, card: Rect::ZERO, row: Rect::ZERO, left: 0.0 }.place(300.0, None, &DARK).height < 0.0));
        }
    }
}
