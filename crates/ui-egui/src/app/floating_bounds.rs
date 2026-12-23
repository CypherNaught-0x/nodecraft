//! The shell's panel area for floating panels (#957): below the application row and clear of
//! open Search and Discussions. View state only; see `crate::floating`.
use super::*;

impl NodeCraftApp {
    /// Where floating panels may sit this frame, from the top bar already drawn. Open Search
    /// and Discussions are pinned chrome above panels, so the area leaves them clear and
    /// clamping moves a panel out from under them rather than hiding its header.
    pub(super) fn floating_bounds(&self) -> crate::floating::Bounds {
        let t = self.theme.tokens();
        let mut top = self.topbar_rect().bottom() + t.navigation_gap;
        let mut right = self.viewport.right();
        let mut home = self.viewport.right() - t.navigation_margin;
        if !self.on_sheet() {
            if self.search.open {
                top = top.max(self.search_rect().bottom() + t.navigation_gap);
            }
            if self.comments.open {
                let left = self.discussion_rect().left() - t.navigation_gap;
                right = right.min(left);
                home = home.min(left);
            }
        }
        let top = top.min(self.viewport.bottom());
        let right = right.max(self.viewport.left());
        // Notices that found no other room; never more than half of what there is.
        let strip = self.notices.strip().min((self.viewport.bottom() - top) / 2.0);
        let area = Rect::from_min_max(Pos2::new(self.viewport.left(), top), Pos2::new(right, self.viewport.bottom() - strip));
        // A window too short to leave a panel useful room above the minimap's strip gives it the
        // whole area, and the strip goes while a panel reaches into it (`cover_navigation`).
        let clear = crate::navigation::layout(self.viewport, self.navigation.visible, t).overlay.top() - t.navigation_gap - top;
        let opens = if clear >= t.card_width { clear.min(area.height()) } else { area.height() };
        crate::floating::Bounds { area, opens, home: Pos2::new(home.max(area.left()).min(area.right()), top) }
    }

    /// Publishes [`Self::floating_bounds`]; call once a frame before drawing any panel.
    pub(super) fn publish_floating_bounds(&self, ctx: &egui::Context) {
        crate::floating::set_bounds(ctx, self.floating_bounds());
        crate::floating::set_lent(ctx, self.notices.strip() > 0.0);
    }

    /// Hides the map and its row while a panel has their room: they are drawn over panels and
    /// would take the clicks meant for its last controls. Only in a window so short that panels
    /// get the whole area; elsewhere they open above the map. Call it before the canvas is drawn,
    /// and again once the panels are (`drawn`), which asks for another frame when that changed.
    pub(super) fn cover_navigation(&mut self, ctx: &egui::Context, drawn: bool) {
        let bounds = self.floating_bounds();
        let overlay = crate::navigation::layout(self.viewport, self.navigation.visible, self.theme.tokens()).overlay;
        let covered =
            !self.on_sheet() && (self.notices.strip() > 0.0 || bounds.opens >= bounds.area.height() && crate::floating::reaches(ctx, overlay, !drawn));
        if !drawn {
            self.navigation.covered = covered;
        } else if self.navigation.covered != covered {
            ctx.request_repaint();
        }
    }
}
