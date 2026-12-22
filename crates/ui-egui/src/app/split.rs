//! "Split into grid" (#86) from a card's context menu. Decoding the image and encoding its tiles
//! can take seconds, so a worker does it: the canvas stays usable, a small panel says what is
//! going on and can cancel it, and the tiles appear in one undo step once they are ready.
use super::NodeCraftApp;
use crate::{ids, theme::Tokens};
use nodecraft_engine::split::{CutTiles, Split, cut_split, place_split, plan_split};
use nodecraft_format::asset_source::TransferCancel;
use nodecraft_types::{CanvasId, Error, NodeId};
use std::sync::{Arc, mpsc};

/// A split whose tiles are being cut.
pub(super) struct Splitting {
    /// The project it belongs to; another opened meanwhile gets nothing added.
    session: Arc<()>,
    canvas: CanvasId,
    tiles: usize,
    cancel: TransferCancel,
    pub(super) result: mpsc::Receiver<Result<CutTiles, Error>>,
}

impl Drop for Splitting {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl NodeCraftApp {
    /// Starts splitting `node`'s image into `rows` × `columns` Image nodes laid out beside it,
    /// which [`Self::poll_split`] adds and selects once they are cut.
    pub(super) fn split_grid(&mut self, node: NodeId, rows: u32, columns: u32, t: &Tokens) {
        if self.comments.drag.is_some() || self.comments.gesture_cancelled {
            self.notice = self.notices.warning("Finish moving the discussion pin before splitting an image.");
            return;
        }
        if self.splitting.is_some() {
            self.notice = self.notices.warning("An image is already being split; wait for it or cancel it.");
            return;
        }
        let document = self.session.document();
        let revision = self.session.revision();
        let count = rows.saturating_mul(columns) as usize;
        let mut new_ids: Vec<NodeId> = Vec::with_capacity(count);
        for index in 0..count {
            match ids::node_id(document, ("split", node, revision, index)).filter(|id| !new_ids.contains(id)) {
                Some(id) => new_ids.push(id),
                None => {
                    self.notice = self.notices.error("Couldn't allocate node ids; try again.");
                    return;
                }
            }
        }
        // Tiles are new Image cards, so space them by an Image card's size, not the source's.
        let tile = nodecraft_engine::create_cmds::instance(self.session.kinds(), "source.image", node).map(|mut tile| {
            if let Some(asset) = document.canvases().get(&self.canvas).and_then(|canvas| canvas.nodes().get(&node)).and_then(nodecraft_engine::split::image_of)
            {
                tile.params.insert("asset".into(), nodecraft_types::Value::Media(asset.clone()));
            }
            tile
        });
        let size = match tile {
            Ok(tile) => super::payload_rect(&self.session, &tile, t).size(),
            Err(error) => {
                self.notice = self.notices.error(error.message);
                return;
            }
        };
        let step = (size.x + t.card_padding * 4.0, size.y + t.card_padding * 4.0);
        let split = Split { canvas: self.canvas, node, rows, columns, ids: &new_ids, step };
        let job = match plan_split(&self.session, &split) {
            Ok(job) => job,
            Err(error) => {
                self.notice = self.notices.error(error.message);
                return;
            }
        };
        let (send, result) = mpsc::channel();
        let cancel = TransferCancel::default();
        let stop = cancel.clone();
        let work = move || {
            // The split may have been cancelled; then nobody listens, which is fine.
            let _ = send.send(cut_split(job, &stop));
        };
        #[cfg(not(target_arch = "wasm32"))]
        if std::thread::Builder::new().name("nodecraft-split".into()).spawn(work).is_err() {
            self.notice = self.notices.error("The image couldn't be split; restart the app to try again.");
            return;
        }
        // The browser has no worker threads: the frame waits for the tiles.
        #[cfg(target_arch = "wasm32")]
        work();
        self.notice = None;
        self.splitting = Some(Splitting { session: self.session.view_identity(), canvas: self.canvas, tiles: count, cancel, result });
    }

    /// Adds the tiles once they are cut; until then says so, with a Cancel button.
    pub(super) fn poll_split(&mut self, ctx: &egui::Context, t: &Tokens) {
        let Some(splitting) = self.splitting.take() else { return };
        if !Arc::ptr_eq(&splitting.session, &self.session.view_identity()) {
            self.notice = self.notices.warning("Another project opened while an image was being split; nothing was added.");
            return;
        }
        // Finished tiles wait for a discussion pin that is being moved, which an edit would cancel.
        let held = self.comments.drag.is_some() || self.comments.gesture_cancelled;
        match if held { Err(mpsc::TryRecvError::Empty) } else { splitting.result.try_recv() } {
            Ok(Ok(tiles)) => {
                match place_split(&mut self.session, tiles) {
                    Ok(made) => {
                        if self.canvas == splitting.canvas {
                            self.selection.replace(made.into_iter().collect());
                        }
                    }
                    Err(error) => self.notice = self.notices.error(error.message),
                }
                ctx.request_repaint();
                return;
            }
            Ok(Err(error)) => {
                self.notice = self.notices.error(error.message);
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.notice = self.notices.error("The image couldn't be split; nothing was added. Try again.");
                return;
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
        let cancel = egui::Area::new(egui::Id::new("split_progress"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::LEFT_BOTTOM, egui::Vec2::new(t.card_padding, -t.card_padding * 6.0))
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(t.panel_fill)
                    .inner_margin(t.card_padding)
                    .show(ui, |ui| {
                        ui.label(format!("Splitting the image into {}…", splitting.tiles));
                        ui.button("Cancel split").clicked()
                    })
                    .inner
            })
            .inner;
        if cancel {
            self.notice = Some("Split cancelled; nothing was added.".into());
        } else {
            self.splitting = Some(splitting);
            ctx.request_repaint_after(std::time::Duration::from_millis(30));
        }
    }
}
