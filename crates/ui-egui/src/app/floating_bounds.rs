//! The shell's panel area for floating panels (#957): below the bars, right of the rail, left of the
//! dock and clear of open Search. View state only; see `crate::floating` and `shell::Frame`.
use super::*;

impl NodeCraftApp {
    /// Where floating panels may sit this frame. Open Search is pinned chrome above panels, so the area
    /// leaves it clear and clamping moves a panel out from under it rather than hiding its header.
    pub(super) fn floating_bounds(&self) -> crate::floating::Bounds {
        let t = self.theme.tokens();
        let frame = self.shell_frame();
        let (mut top, mut begins) = (frame.content.top(), frame.top);
        let home = frame.actions.right().min(frame.content.right());
        if let Some(search) = frame.search {
            top = top.max(search.bottom() + t.navigation_gap);
            begins = top;
        }
        let top = top.min(self.viewport.bottom());
        let right = frame.content.right().max(frame.content.left());
        // Notices that found no other room; never more than half of what there is.
        let strip = self.notices.strip().min((self.viewport.bottom() - top) / 2.0);
        let area = Rect::from_min_max(Pos2::new(frame.content.left(), top), Pos2::new(right, self.viewport.bottom() - strip));
        // A window too short to leave a panel useful room above the minimap's strip gives it the
        // whole area, and the strip goes while a panel reaches into it (`cover_navigation`).
        let clear = crate::navigation::layout(self.beside_dock(), self.navigation.visible, t).overlay.top() - t.navigation_gap - top;
        let opens = if clear >= t.card_width { clear.min(area.height()) } else { area.height() };
        let window = self.viewport.bottom() - frame.top.min(frame.content.top());
        crate::floating::Bounds { area, opens, window, corner: self.corner_piece(), home: Pos2::new(home.max(area.left()).min(area.right()), begins.min(top)) }
    }

    /// What stands in a corner of the canvas: the zoom pill with the map, or in the smallest windows the
    /// button that adds a node.
    pub(super) fn corner_piece(&self) -> Option<Rect> {
        let frame = self.shell_frame();
        if frame.room == super::shell::Room::Tiny {
            return frame.rail;
        }
        (!self.on_sheet()).then(|| crate::navigation::layout(self.beside_dock(), self.navigation.visible, self.theme.tokens()).overlay)
    }

    /// Publishes [`Self::floating_bounds`]; call once a frame before drawing any panel.
    pub(super) fn publish_floating_bounds(&self, ctx: &egui::Context) {
        crate::floating::set_bounds(ctx, self.floating_bounds());
        let frame = self.shell_frame();
        let dock = self.shell.dock.holder().zip(frame.dock);
        crate::floating::set_dock(ctx, dock.map(|(panel, rect)| crate::floating::Dock { id: panel.id(), rect, beside: frame.beside }));
        crate::floating::set_lent(ctx, self.notices.strip() > 0.0);
    }

    /// Hides the map and its row while a panel has their room: they are drawn over panels and
    /// would take the clicks meant for its last controls. A panel opens above the map where there
    /// is room; one a pinned panel pushed down, or a person moved, can still reach it. Call it
    /// before the canvas is drawn, and again once the panels are (`drawn`), which asks for another
    /// frame when that changed.
    pub(super) fn cover_navigation(&mut self, ctx: &egui::Context, drawn: bool) {
        let frame = self.shell_frame();
        let tiny = frame.room == super::shell::Room::Tiny;
        let filled = frame.dock.is_some() && !frame.beside;
        // The smallest windows have the button that adds a node instead, in the other corner; notices
        // stand beside it.
        let (corner, taken) = if tiny {
            (frame.rail, false)
        } else {
            (Some(crate::navigation::layout(self.beside_dock(), self.navigation.visible, self.theme.tokens()).overlay), self.notices.strip() > 0.0)
        };
        let reached = || corner.is_some_and(|rect| crate::floating::reaches(ctx, rect, !drawn));
        let covered = !self.on_sheet() && (filled || taken || reached());
        self.navigation.away = tiny;
        if !drawn {
            self.navigation.covered = covered;
        } else if self.navigation.covered != covered {
            ctx.request_repaint();
        }
    }
}
