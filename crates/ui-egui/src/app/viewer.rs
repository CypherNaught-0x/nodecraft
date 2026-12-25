//! The image viewer: a card's picture large, to zoom into and to go through its results with, and two
//! pictures compared by a wipe, side by side or by what differs. The two are of one card, of two, or
//! of one batch, and below them stands which recorded settings differ.
//!
//! What is looked at is view state. Nothing here runs anything, and only **Use this result** changes
//! the project, by the command the results strip uses. [`crate::loupe`] has the pictures themselves,
//! within a fixed amount of memory.
use super::*;
use crate::controls::{self, Entry, Look, Size, Tile};
use crate::feedback::sign;
use crate::history::choose::{self, Choosing};
use crate::icons::Icon;
use crate::loupe::{Loupe, frame_of, placed};
use crate::preview::Preview;
use crate::type_roles::Role;
use egui::{FontId, Id, Key, TextureId};
use nodecraft_engine::continue_cmds::Chosen;
use nodecraft_engine::generation_catalog::GenerationCatalogStamp;
use nodecraft_engine::result_settings::{Difference, Recorded};
use nodecraft_types::{AssetRef, GenerationId};

mod shelf;
mod stage;
pub(in crate::app) use shelf::Spot;
use shelf::{Entry as Picture, Shelf};
use stage::{Stage, View};

pub(in crate::app) const PANEL: &str = "image_viewer";
/// Points the arrow keys move a picture by.
const KEY_PAN: f32 = 60.0;
/// The part of the way the arrow keys move the wipe, and with Shift.
const KEY_WIPE: [f32; 2] = [0.02, 0.1];
/// How much brighter the difference is shown when asked for.
const BRIGHTER: u8 = 8;
/// Characters of a setting's text that are shown, and that are said on hover.
const WORDS: [usize; 2] = [240, 2000];
/// The most lines a setting takes.
const LINES: usize = 3;

pub(in crate::app) const COMPARE: &str = "Compare";
pub(in crate::app) const COMPARE_ABOUT: &str = "Show two pictures over or beside each other, and which settings differ";
const SMALLER: &str = "Zoom out";
const LARGER: &str = "Zoom in";

/// How two pictures are compared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum Way {
    #[default]
    Wipe,
    Beside,
    Difference,
}

const WAYS: [(Way, &str); 3] = [(Way::Wipe, "Wipe"), (Way::Beside, "Side by side"), (Way::Difference, "Difference")];

/// What the person asked for. `second` is about the one the first is compared with.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    Step {
        second: bool,
        by: i32,
    },
    Use {
        second: bool,
    },
    /// Ticks it to go on with, or takes the tick away.
    Tick {
        second: bool,
    },
    /// Goes on with everything that is ticked.
    Continue,
    Compare,
    Details,
    Pan(Vec2),
    Zoom(f32),
    Fit,
    Own,
    Wipe(f32),
}

/// What was read about how two results were made, and when.
struct Told {
    pair: [Recorded; 2],
    revision: u64,
    catalog: Option<GenerationCatalogStamp>,
    differences: Result<Vec<Difference>, String>,
}

/// What the viewer remembers. The way of comparing stays for the next pictures, the rest doesn't.
pub(in crate::app) struct Viewer {
    /// What it was opened on.
    on: Option<(CanvasId, NodeId)>,
    /// The one looked at; `None` for the one its card uses, whichever that is.
    first: Option<Spot>,
    /// The one it is compared with.
    second: Option<Spot>,
    pub(in crate::app) way: Way,
    /// Where the wipe is, from 0 to 1.
    wipe: f32,
    bright: bool,
    pub(in crate::app) view: View,
    /// What became of a picture that is gone.
    said: Option<&'static str>,
    shelves: Vec<Shelf>,
    told: Option<Told>,
    pub(in crate::app) loupe: Loupe,
    /// The size the pictures are shown at together, as last known.
    frame: Option<[u32; 2]>,
    /// How tall all below the picture was, as last drawn.
    below: Option<f32>,
    /// Asked for by keys in this frame.
    keys: Vec<Act>,
    /// What had the keyboard when it opened.
    from: Option<Id>,
    /// It was closed by a key, so that gets it back.
    returns: bool,
    /// The picture is to get the keyboard, once it is drawn.
    takes: bool,
}

impl Default for Viewer {
    fn default() -> Self {
        Self {
            on: None,
            first: None,
            second: None,
            way: Way::default(),
            wipe: 0.5,
            bright: false,
            view: View::default(),
            said: None,
            shelves: Vec::new(),
            told: None,
            loupe: Loupe::default(),
            frame: None,
            below: None,
            keys: Vec::new(),
            from: None,
            returns: false,
            takes: false,
        }
    }
}

impl Viewer {
    /// Gives the keyboard back when a key closed it, and lets go of all it was opened on.
    fn leave(&mut self, ctx: &egui::Context) {
        if let Some(from) = self.from.filter(|_| self.returns) {
            ctx.memory_mut(|m| m.request_focus(from));
        }
        self.close();
    }

    /// Lets go of all it was opened on.
    fn close(&mut self) {
        if self.on.is_some() || self.first.is_some() || self.second.is_some() {
            let mut loupe = std::mem::take(&mut self.loupe);
            loupe.close();
            *self = Self { way: self.way, bright: self.bright, loupe, ..Self::default() };
        }
    }

    /// While what it shows isn't on the screen it keeps no picture of it.
    pub(in crate::app) fn rest(&mut self) {
        self.loupe.close();
    }

    #[cfg(test)]
    pub(in crate::app) fn compares(&self) -> Option<[Option<Spot>; 2]> {
        self.second.map(|second| [self.first, Some(second)])
    }
}

/// One of the pictures shown, or what is there instead.
struct Side {
    spot: Spot,
    /// "Result 2 of 3", with the card's name before it when they are of two cards.
    name: String,
    picture: Result<AssetRef, &'static str>,
    /// How large it is, once that is known, or why it can't be.
    size: Option<[u32; 2]>,
    unknown: Option<&'static str>,
    small: Preview,
    call: usize,
    in_use: bool,
    /// Whether there is one before and after it.
    beside: [bool; 2],
    /// What ticking it chooses.
    value: Option<Chosen>,
}

impl Side {
    fn recorded(&self, canvas: CanvasId) -> Option<Recorded> {
        self.spot.result.map(|generation| Recorded { canvas, id: self.spot.node, generation, call: self.call })
    }

    /// Whether it is drawn from shapes rather than made of pixels.
    fn drawn(&self) -> bool {
        self.picture.as_ref().is_ok_and(|asset| asset.mime.essence() == nodecraft_media::svg::MIME)
    }

    fn small(&self, frame: [u32; 2]) -> Option<(TextureId, Rect)> {
        match self.small {
            Preview::Ready { texture, size, .. } => Some((texture, placed(size, frame))),
            _ => None,
        }
    }
}

/// "1024 × 768".
fn measure([w, h]: [u32; 2]) -> String {
    format!("{w} × {h}")
}

fn pane(second: bool) -> Id {
    Id::new(PANEL).with(("picture", second))
}

fn wipe_id() -> Id {
    Id::new(PANEL).with("wipe")
}

fn layer(ctx: &egui::Context) -> egui::LayerId {
    crate::floating::drawn_in(ctx, Id::new(PANEL))
}

const SELECT: &str = "Select a card that shows a picture, or two to compare them";

/// The two selected cards when both show a picture, from left to right, or why they can't be compared.
pub(in crate::app) fn two_of(canvas: &Canvas, selection: &Selection) -> Result<[NodeId; 2], &'static str> {
    let mut cards: Vec<&Node> = selection.nodes().iter().filter_map(|id| canvas.nodes().get(id)).take(3).collect();
    cards.sort_by(|a, b| a.pos.x.total_cmp(&b.pos.x).then(a.pos.y.total_cmp(&b.pos.y)));
    match cards.as_slice() {
        [a, b] if [a, b].iter().all(|node| nodecraft_engine::split::preview_image_of(node).is_some()) => Ok([a.id, b.id]),
        [_, _] => Err("Both selected cards have to show a picture"),
        _ => Err(SELECT),
    }
}

impl NodeCraftApp {
    /// Opens the viewer on `first`, or on what its card uses, beside `second` when there is one.
    pub(in crate::app) fn view_picture(&mut self, node: NodeId, first: Option<Spot>, second: Option<Spot>) {
        self.viewing.close();
        // A second one belongs to a first that stays.
        let first = first.or_else(|| second.and_then(|_| self.spot_in_use(node)));
        self.viewer = Some(node);
        (self.viewing.on, self.viewing.first, self.viewing.second) = (None, first, second);
    }

    /// The picture `node` shows, when it is one.
    pub(in crate::app) fn spot_in_use(&self, node: NodeId) -> Option<Spot> {
        self.shelf_of(node)?.in_use().filter(|entry| entry.picture.is_ok()).map(|entry| entry.spot)
    }

    /// The first picture of a result, to view or to compare.
    pub(in crate::app) fn spot_of(&self, node: NodeId, result: GenerationId) -> Option<Spot> {
        let shelf = self.shelf_of(node)?;
        shelf.entries.iter().find(|entry| entry.spot.result == Some(result) && entry.picture.is_ok()).map(|entry| entry.spot)
    }

    /// The picture of one item of the batch result `node` uses.
    pub(in crate::app) fn spot_of_item(&self, node: NodeId, item: usize) -> Option<Spot> {
        let shelf = self.shelf_of(node)?;
        shelf.entries.iter().find(|entry| entry.in_use && entry.fan == Some(item) && entry.picture.is_ok()).map(|entry| entry.spot)
    }

    pub(in crate::app) fn compare_selected(&mut self) {
        let canvas = self.session.document().canvases().get(&self.canvas);
        match canvas.map_or(Err(SELECT), |canvas| two_of(canvas, &self.selection)) {
            Ok([a, b]) => {
                let second = self.spot_in_use(b);
                self.view_picture(a, None, second);
            }
            Err(why) => self.notice = self.notices.warning(why),
        }
    }

    /// Whether two cards are selected that both show a picture.
    pub(in crate::app) fn compares_two(&self) -> bool {
        self.session.document().canvases().get(&self.canvas).is_some_and(|canvas| two_of(canvas, &self.selection).is_ok())
    }

    /// Why `view.viewer` has nothing to open.
    pub(in crate::app) fn viewable(&self) -> Result<(), &'static str> {
        let canvas = self.session.document().canvases().get(&self.canvas).ok_or(SELECT)?;
        match self.browse_selected_card().and_then(|card| canvas.nodes().get(&card)) {
            Some(card) => nodecraft_engine::split::preview_image_of(card).map(|_| ()).ok_or(SELECT),
            None => two_of(canvas, &self.selection).map(|_| ()),
        }
    }

    /// What `view.viewer` opens: two selected cards compared, or the picture of the selected one.
    pub(in crate::app) fn view_selected(&mut self) {
        match (self.viewable(), self.browse_selected_card()) {
            (Err(why), _) => self.notice = self.notices.warning(why),
            (Ok(()), Some(card)) => self.view_picture(card, None, None),
            (Ok(()), None) => self.compare_selected(),
        }
    }

    /// Whether `ctx`'s pointer is over the viewer, whose pictures take the wheel and a pinch.
    pub(in crate::app) fn over_viewer(&self, ctx: &egui::Context) -> bool {
        self.viewer.is_some() && ctx.pointer_hover_pos().is_some_and(|at| ctx.layer_id_at(at) == Some(layer(ctx)))
    }

    /// Takes the viewer's keys out of the frame's input while it has the keyboard, before the canvas
    /// reads them: an arrow is no way to another result of the selected card there, and Delete
    /// deletes nothing.
    pub(in crate::app) fn take_viewer_keys(&mut self, ctx: &egui::Context, blocked: bool) {
        self.viewing.keys.clear();
        if self.viewer.is_none() || blocked || egui::Popup::is_any_open(ctx) {
            return;
        }
        let Some(focused) = ctx.memory(|m| m.focused()) else { return };
        let on = [pane(false), pane(true), wipe_id()].iter().position(|id| *id == focused);
        if on.is_none() && ctx.read_response(focused).is_none_or(|response| response.layer_id != layer(ctx)) {
            return;
        }
        let mut events = ctx.input_mut(|i| std::mem::take(&mut i.events));
        let keys = &mut self.viewing.keys;
        events.retain(|event| match event {
            egui::Event::Key { key, pressed, modifiers, .. } => {
                let (act, taken) = act_of(*key, *modifiers, on.map(|on| on == 2));
                keys.extend(act.filter(|_| *pressed));
                !taken
            }
            egui::Event::Text(_) => on.is_none(),
            _ => true,
        });
        ctx.input_mut(|i| i.events = events);
    }

    /// `node`'s pictures as they are now.
    fn shelf_of(&self, node: NodeId) -> Option<Shelf> {
        let node = self.session.document().canvases().get(&self.canvas)?.nodes().get(&node)?;
        let title = crate::card::title(node, self.session.kinds().get(&node.kind).ok().map(|kind| kind.descriptor()));
        Some(Shelf::of(node, title, self.session.revision()))
    }

    /// Where `node`'s pictures are among `shelves`, read again only when the project changed.
    fn shelve(&self, shelves: &mut Vec<Shelf>, node: NodeId) -> Option<usize> {
        let at = shelves.iter().position(|shelf| shelf.node == node);
        if let Some(at) = at
            && shelves.get(at).is_some_and(|shelf| shelf.revision == self.session.revision())
        {
            return Some(at);
        }
        let shelf = self.shelf_of(node)?;
        match at.and_then(|at| shelves.get_mut(at)) {
            Some(place) => *place = shelf,
            None => shelves.push(shelf),
        }
        shelves.iter().position(|shelf| shelf.node == node)
    }

    /// Whichever of a card's pictures `spot` is, or the one the card uses.
    fn looked_at<'a>(&self, shelves: &'a mut Vec<Shelf>, node: NodeId, spot: Option<Spot>) -> Option<(&'a Shelf, &'a Picture)> {
        let at = self.shelve(shelves, node)?;
        let shelf = shelves.get(at)?;
        let entry = match spot {
            Some(spot) => shelf.entries.get(shelf.find(spot)?),
            None => shelf.in_use().or(shelf.entries.last()),
        };
        Some((shelf, entry?))
    }

    /// What the picture `from` is compared with unless another is chosen: that of the other selected
    /// card, the one its card uses, or the one before or after it.
    fn partner(&self, shelves: &mut Vec<Shelf>, from: Spot) -> Result<Spot, &'static str> {
        let nodes = self.selection.nodes();
        if nodes.len() == 2
            && nodes.contains(&from.node)
            && let Some(other) = nodes.iter().find(|id| **id != from.node)
            && let Some((_, entry)) = self.looked_at(shelves, *other, None)
            && entry.picture.is_ok()
        {
            return Ok(entry.spot);
        }
        let shelf = self.shelve(shelves, from.node).and_then(|at| shelves.get(at));
        let used = shelf.and_then(Shelf::in_use).filter(|entry| entry.spot != from && entry.spot.result != from.result && entry.picture.is_ok());
        let near = || shelf.and_then(|shelf| shelf.beside(from, -1, false).or_else(|| shelf.beside(from, 1, false)));
        let why = "There is only one picture here. Select another card that has one as well to compare the two.";
        used.or_else(near).map(|entry| entry.spot).ok_or(why)
    }

    /// The image viewer, which the toolbar's Expand, a result's menu and `view.viewer` open. It closes
    /// when its card goes, or has nothing left to show.
    pub(in crate::app) fn image_viewer(&mut self, ctx: &egui::Context) {
        let t = *self.theme.tokens();
        let mut v = std::mem::take(&mut self.viewing);
        if self.tool_escape.take_if(|tool| *tool == ToolEscape::Viewer).is_some() {
            (self.viewer, v.returns) = (None, true);
        }
        // Its canvas was left; opened there anew, it is on that one.
        if let (Some(id), Some((canvas, node))) = (self.viewer, v.on)
            && (canvas != self.canvas || node != id)
        {
            if node == id {
                self.viewer = None;
            }
            v.close();
        }
        let Some(id) = self.viewer else {
            v.leave(ctx);
            self.viewing = v;
            return;
        };
        if v.on.is_none() {
            (v.on, v.takes) = (Some((self.canvas, id)), true);
            v.from = ctx.memory(|m| m.focused());
        }
        for act in v.keys.clone() {
            self.go_on(&mut v, id, act);
        }
        v.loupe.begin(ctx);
        let shown = self.sides(ctx, &mut v, &t);
        let acts = match shown {
            Some((id, sides)) => {
                self.viewer = Some(id);
                v.on = Some((self.canvas, id));
                self.viewer_window(ctx, &mut v, sides, &t)
            }
            None => {
                self.viewer = None;
                Vec::new()
            }
        };
        let Some(id) = self.viewer else {
            v.leave(ctx);
            self.viewing = v;
            return;
        };
        for act in &acts {
            self.go_on(&mut v, id, *act);
        }
        let first = v.first;
        self.viewing = v;
        if acts.contains(&Act::Continue) {
            self.continue_chosen(None, &t);
        }
        if acts.contains(&Act::Details) {
            let at = self.shelf_of(id).and_then(|shelf| {
                let entry = first.and_then(|spot| shelf.entries.iter().find(|entry| entry.spot == spot)).or(shelf.in_use())?;
                Some(Recorded { canvas: self.canvas, id, generation: entry.spot.result?, call: entry.call })
            });
            let was = self.details.open;
            self.open_details(at);
            self.details_over(ctx, was);
        }
        if !acts.is_empty() {
            ctx.request_repaint();
        }
    }

    /// Goes to another picture, starts or ends a comparison, or uses a result. The rest is the window's.
    fn go_on(&mut self, v: &mut Viewer, id: NodeId, act: Act) {
        if matches!(act, Act::Step { .. } | Act::Use { .. } | Act::Compare) {
            v.said = None;
        }
        let spot_of = |app: &Self, v: &mut Viewer, second: bool| {
            let (node, spot) = if second { (v.second?.node, v.second) } else { (id, v.first) };
            app.looked_at(&mut v.shelves, node, spot).map(|(_, entry)| (entry.spot, entry.picture.is_ok()))
        };
        match act {
            // While comparing the arrow keys go through what the first is compared with.
            Act::Step { second, by } => {
                let second = second && v.second.is_some();
                let Some((from, _)) = spot_of(self, v, second) else { return };
                let Some(shelf) = v.shelves.iter().find(|shelf| shelf.node == from.node) else { return };
                let Some(next) = shelf.beside(from, by, v.second.is_none()) else { return };
                let follows = v.second.is_none() && shelf.in_use().is_some_and(|used| used.spot == next.spot);
                let next = (!follows).then_some(next.spot);
                *(if second { &mut v.second } else { &mut v.first }) = next;
            }
            Act::Compare if v.second.is_some() => {
                (v.second, v.below) = (None, None);
            }
            Act::Compare => {
                let Some((first, true)) = spot_of(self, v, false) else { return };
                if let Ok(second) = self.partner(&mut v.shelves, first) {
                    (v.first, v.second, v.below) = (Some(first), Some(second), None);
                }
            }
            Act::Use { second } => {
                let Some((Spot { node, result: Some(generation), .. }, _)) = spot_of(self, v, second) else { return };
                let params = json!({"canvas": self.canvas, "id": node, "generation": generation});
                match self.session.dispatch("history.select", &params) {
                    Ok(_) => self.notice = None,
                    Err(error) => self.notice = self.notices.error(crate::palette::sentence(&error.message)),
                }
            }
            // App mode's form looks at results of its own card, and Continue makes cards on the canvas under it.
            Act::Tick { .. } if self.over_form(app_mode::Over::Viewer) => {}
            Act::Tick { second } => {
                let (node, spot) = match v.second {
                    Some(spot) if second => (spot.node, Some(spot)),
                    _ => (id, v.first),
                };
                if let Some(value) = self.looked_at(&mut v.shelves, node, spot).and_then(|(_, entry)| entry.value.clone()) {
                    self.tick_values(&[value]);
                }
            }
            Act::Continue | Act::Details | Act::Pan(_) | Act::Zoom(_) | Act::Fit | Act::Own | Act::Wipe(_) => {}
        }
    }

    /// What is to be shown now, with the card the viewer is on: what was looked at may be gone.
    fn sides(&mut self, ctx: &egui::Context, v: &mut Viewer, t: &Tokens) -> Option<(NodeId, Vec<Side>)> {
        const GONE: &str = "That result is gone. This is the one its card uses now.";
        let mut id = self.viewer?;
        if let Some(second) = v.second {
            let there = |v: &mut Viewer, spot: Spot| self.looked_at(&mut v.shelves, spot.node, Some(spot)).is_some();
            let first = v.first.is_none_or(|first| there(v, first));
            if !there(v, second) {
                (v.second, v.below, v.said) = (None, None, Some("The picture it was compared with is gone."));
            } else if !first {
                (id, v.first, v.second, v.below) = (second.node, Some(second), None, None);
                v.said = Some("The other picture is gone.");
            }
        }
        if v.first.is_some() && self.looked_at(&mut v.shelves, id, v.first).is_none() {
            (v.first, v.said) = (None, Some(GONE));
        }
        let several = v.second.is_some_and(|second| second.node != id);
        let mut sides = Vec::new();
        for (node, spot) in [(id, v.first)].into_iter().chain(v.second.map(|spot| (spot.node, Some(spot)))) {
            let any = v.second.is_none();
            let (shelf, entry) = self.looked_at(&mut v.shelves, node, spot)?;
            let name = if several { format!("{} · {}", shelf.title, entry.name) } else { entry.name.clone() };
            let beside = [-1, 1].map(|by| shelf.beside(entry.spot, by, any).is_some());
            let (spot, picture, call, in_use, value) = (entry.spot, entry.picture.clone(), entry.call, entry.in_use, entry.value.clone());
            let assets = self.session.assets();
            let small = match &picture {
                Ok(asset) => self.previews.request_asset(ctx, asset, t.viewer_width * ctx.pixels_per_point(), || assets.preview_read(asset)),
                Err(_) => Preview::Unavailable(""),
            };
            let size = match (&small, picture.as_ref().map(|asset| (asset.meta.width, asset.meta.height))) {
                (Preview::Ready { source_size, .. }, _) => Some(*source_size),
                (_, Ok((Some(w), Some(h)))) => Some([w, h]),
                _ => None,
            };
            let size = size.filter(|size| !size.contains(&0));
            // What a model made has no size recorded, and there may be no small copy that tells it.
            let size = match &picture {
                Ok(asset) => v.loupe.size(ctx, asset.into(), size, |_| assets.preview_read(asset)),
                Err(_) => Ok(None),
            };
            let (size, unknown) = (size.ok().flatten(), size.err());
            sides.push(Side { spot, name, picture, size, unknown, small, call, in_use, beside, value });
        }
        Some((id, sides))
    }

    /// Reads which settings differ, once for each state of what that depends on.
    fn read_differences(&self, v: &mut Viewer, sides: &[Side]) {
        let [first, second] = sides else {
            v.told = None;
            return;
        };
        let (Some(a), Some(b)) = (first.recorded(self.canvas), second.recorded(self.canvas)) else {
            v.told = None;
            return;
        };
        let (pair, revision, catalog) = ([a, b], self.session.revision(), self.session.generation_catalog_stamp().ok());
        if v.told.as_ref().is_none_or(|told| told.pair != pair || told.revision != revision || told.catalog != catalog) {
            let differences = self.session.result_differences(a, b).map_err(|error| crate::palette::sentence(&error.message));
            v.told = Some(Told { pair, revision, catalog, differences });
        }
    }

    fn viewer_window(&mut self, ctx: &egui::Context, v: &mut Viewer, sides: Vec<Side>, t: &Tokens) -> Vec<Act> {
        self.read_differences(v, &sides);
        let edits = self.session.access().role.edits();
        let partner = match sides.as_slice() {
            [Side { spot, picture: Ok(_), .. }] => self.partner(&mut v.shelves, *spot).map(|_| ()),
            [_] => Err("Only pictures can be compared"),
            _ => Ok(()),
        };
        v.shelves.retain(|shelf| sides.iter().any(|side| side.spot.node == shelf.node) || self.selection.contains(shelf.node));
        let id = Id::new(PANEL);
        let title = v.shelves.iter().find(|shelf| sides.first().is_some_and(|side| side.spot.node == shelf.node)).map(|shelf| shelf.title.clone());
        let (mut open, mut foot) = (true, Vec::new());
        // Two of them come with a good deal more below them.
        let roomy = crate::floating::roomy(ctx, t) && (sides.len() < 2 || crate::floating::body_room(ctx, id, t) >= t.card_width * 1.4);
        // A picture nothing made has nothing to say about it.
        let made = matches!(sides.as_slice(), [side] if side.spot.result.is_some());
        let uses = made && edits && sides.first().is_some_and(|side| !side.in_use);
        let choosing = self.chosen.shown();
        let chooses = edits && !self.over_form(app_mode::Over::Viewer);
        let ticked = chooses && !choosing.picks.is_empty();
        let footer = made.then_some(|ui: &mut egui::Ui| {
            // One main button on the panel: going on with the ticked ones, once there are any.
            let look = if ticked { Look::Secondary } else { Look::Primary };
            if uses && controls::button("Use this result").look(look).show(ui, t).clicked() {
                foot.push(Act::Use { second: false });
            }
            if controls::button("Details").show(ui, t).on_hover_text(crate::history::DETAILS_ABOUT).clicked() {
                foot.push(Act::Details);
            }
        });
        // What the panel can be tall: it shows a tall picture smaller rather than reach out of the window (#959).
        let footed = if made { crate::floating::footer_room(ctx, id, t) } else { 0.0 };
        let room = (crate::floating::body_room(ctx, id, t) - footed).max(0.0);
        let (session, choosing) = (&self.session, &*choosing);
        let mut window = Window { t, session, prefs: &self.canvas_prefs, v, sides, edits, chooses, choosing, partner, roomy, room, acts: Vec::new() };
        let hint = if window.sides.len() == 1 { title.unwrap_or_default() } else { String::new() };
        let panel = crate::floating::panel(ctx, "Image", id, crate::floating::Home::CenterTop, t).hint(hint).open(&mut open);
        panel.default_width(t.viewer_width).vscroll(!roomy).show_with(ctx, |ui| window.show(ui), footer);
        window.v.loupe.end();
        let mut acts = window.acts;
        acts.extend(foot);
        if !open {
            // A pointer that closed it needs no ring round what it was opened from.
            (self.viewer, v.returns) = (None, !ctx.input(|i| i.pointer.any_released()));
        }
        // A press on a button of the viewer leaves the keyboard with the picture.
        let pressed = ctx.input(|i| i.pointer.any_released());
        if pressed && self.over_viewer(ctx) && ctx.memory(|m| m.focused()).is_none() {
            crate::focus::quietly(ctx, pane(false));
        }
        acts
    }
}

/// What a key does in the viewer, and whether it is the viewer's. `wipe` when that or a picture has the
/// keyboard rather than a button of the window.
fn act_of(key: Key, modifiers: egui::Modifiers, wipe: Option<bool>) -> (Option<Act>, bool) {
    if modifiers.alt || matches!(key, Key::Tab | Key::Escape | Key::Enter | Key::Space) {
        return (None, false);
    }
    let shift = modifiers.shift;
    let act = match key {
        Key::Plus | Key::Equals => Some(Act::Zoom(canvas::KEY_ZOOM_STEP)),
        Key::Minus => Some(Act::Zoom(1.0 / canvas::KEY_ZOOM_STEP)),
        Key::Num0 => Some(Act::Fit),
        Key::Num1 if !modifiers.command => Some(Act::Own),
        Key::C if !modifiers.command => Some(Act::Compare),
        // As the arrow keys, of two it is about the second.
        Key::T if !modifiers.command => Some(Act::Tick { second: !shift }),
        _ => None,
    };
    if act.is_some() || modifiers.command || modifiers.ctrl {
        return (act, act.is_some());
    }
    let Some(wipe) = wipe else { return (None, false) };
    let step = |by: f32| Act::Wipe(by * if shift { KEY_WIPE[1] } else { KEY_WIPE[0] });
    let act = match key {
        Key::ArrowLeft if wipe => Some(step(-1.0)),
        Key::ArrowRight if wipe => Some(step(1.0)),
        Key::Home if wipe => Some(Act::Wipe(-1.0)),
        Key::End if wipe => Some(Act::Wipe(1.0)),
        Key::ArrowLeft if shift => Some(Act::Pan(Vec2::new(KEY_PAN, 0.0))),
        Key::ArrowRight if shift => Some(Act::Pan(Vec2::new(-KEY_PAN, 0.0))),
        Key::ArrowLeft => Some(Act::Step { second: true, by: -1 }),
        Key::ArrowRight => Some(Act::Step { second: true, by: 1 }),
        Key::ArrowUp => Some(Act::Pan(Vec2::new(0.0, KEY_PAN))),
        Key::ArrowDown => Some(Act::Pan(Vec2::new(0.0, -KEY_PAN))),
        _ => None,
    };
    (act, true)
}

/// The window's content for one frame.
struct Window<'a> {
    t: &'a Tokens,
    session: &'a Session,
    prefs: &'a nodecraft_engine::settings::CanvasSettings,
    v: &'a mut Viewer,
    /// One picture, or the two compared.
    sides: Vec<Side>,
    /// The person may change the project.
    edits: bool,
    /// Results can be ticked here, to go on with on the canvas.
    chooses: bool,
    /// What is ticked to go on with.
    choosing: &'a Choosing,
    /// Why there is nothing to compare with.
    partner: Result<(), &'static str>,
    /// Everything fits itself to the window; without the height for that it all scrolls.
    roomy: bool,
    /// How tall the content may be.
    room: f32,
    acts: Vec<Act>,
}

impl Window<'_> {
    fn show(&mut self, ui: &mut egui::Ui) {
        let t = self.t;
        ui.spacing_mut().item_spacing.y = t.space_s;
        let top = ui.cursor().top();
        // While one is still read, all stays as it was: the next one is likely to be as large.
        let waits = self.sides.iter().any(|side| side.picture.is_ok() && side.size.is_none() && side.unknown.is_none());
        self.v.frame = self.v.frame.filter(|_| waits).or_else(|| frame_of(self.sides.iter().filter_map(|side| side.size)));
        self.tools(ui);
        if let Some(said) = self.v.said {
            sign(ui, t, Icon::Info, t.text_muted, said);
        }
        // Only a place to say something in, while there is no size to show anything at.
        let frame = self.v.frame.unwrap_or([4, 3]);
        let two = self.sides.len() == 2;
        let above = ui.cursor().top() - top;
        // Until all below it has been drawn once, about as much as it takes.
        let below = self.v.below.unwrap_or(if two { t.bar_height * 5.0 } else { t.space_m });
        let width = ui.available_width().max(1.0);
        let least = t.card_row_height * 3.0;
        let beside = two && self.v.way == Way::Beside;
        // Two pictures one below the other need twice the height; a very wide one leaves some room round it.
        let natural = width * frame[1] as f32 / frame[0].max(1) as f32 * if beside { 2.0 } else { 1.0 };
        let natural = if natural.is_finite() { natural.clamp(width / 3.0, width * 4.0) } else { width };
        let height = if self.roomy {
            let left = ui.available_height() - below;
            let most = self.room - above - below;
            natural.max(if left.is_finite() { left } else { 0.0 }).min(most)
        } else {
            natural.min(self.room - t.bar_height)
        };
        let (area, _) = ui.allocate_exact_size(Vec2::new(width, height.max(least)), Sense::hover());
        let end = ui.min_rect().bottom();
        let most = self.pictures(ui, area, frame);
        if two {
            self.captions(ui);
            self.ticks(ui);
            self.remarks(ui, most);
            self.settings(ui);
        } else if let Some(Side { picture: Ok(asset), .. }) = self.sides.first()
            && asset.mime.essence() == "image/gif"
        {
            controls::note(ui, t, "Of an animated picture, the first frame is shown.");
        }
        if !two {
            self.ticks(ui);
        }
        ui.add_space(t.space_m - t.space_s);
        let below = ui.min_rect().bottom() - end;
        if self.v.below.is_none_or(|before| (before - below).abs() > 0.5) {
            self.v.below = Some(below);
            ui.ctx().request_repaint();
        }
    }

    /// Which picture or how they are compared, then how large, then whether there are two.
    fn tools(&mut self, ui: &mut egui::Ui) {
        let t = self.t;
        let gap = t.space_s;
        let two = self.sides.len() == 2;
        let ratios = [(None, "Fit"), (Some(1.0), "1:1")];
        // As wide as the widest number, so that nothing moves away from under the pointer.
        let number = controls::width_of(ui, "1600 %", Role::Name.weight(500.0)) + t.min_target.max(t.icon_button_height) * 2.0;
        let tick = controls::width_of(ui, COMPARE, Role::Name.weight(500.0)) + t.check_size + t.space_s;
        let right = number + controls::segmented_width(ui, t, &ratios) + tick + gap * 2.0;
        let left = if two { controls::segmented_width(ui, t, &WAYS) } else { t.card_width * 0.6 };
        let row = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
            let size = Vec2::new(ui.available_width(), t.control_height);
            ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = gap;
                add(ui);
            });
        };
        if ui.available_width() >= left + right + t.space_m {
            row(ui, &mut |ui| {
                let room = ui.available_width() - right - t.space_m;
                ui.allocate_ui_with_layout(Vec2::new(room, t.control_height), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_min_width(room);
                    self.which(ui);
                });
                ui.add_space((ui.available_width() - right).max(0.0));
                self.sizes(ui, number, ratios);
            });
        } else {
            row(ui, &mut |ui| self.which(ui));
            let number = number.min(
                (ui.available_width() - (right - number))
                    .max(controls::width_of(ui, "100 %", Role::Name.weight(500.0)) + t.min_target.max(t.icon_button_height) * 2.0),
            );
            row(ui, &mut |ui| self.sizes(ui, number, ratios));
        }
    }

    fn which(&mut self, ui: &mut egui::Ui) {
        let t = self.t;
        let [side] = self.sides.as_slice() else {
            if controls::segmented(ui, t, "How to compare", &mut self.v.way, &WAYS).changed() {
                self.v.below = None;
            }
            return;
        };
        if side.beside.contains(&true) {
            for (by, icon, name, about, why, can) in [
                (-1, Icon::Left, "Older result", "Show the one before it", "This is the oldest one", side.beside[0]),
                (1, Icon::Right, "Newer result", "Show the one after it", "This is the newest one", side.beside[1]),
            ] {
                if controls::tool_button(ui, t, icon, name, None, about, (!can).then_some(why)).clicked() {
                    self.acts.push(Act::Step { second: false, by });
                }
            }
        }
        let mut words = side.size.map(measure).unwrap_or_default();
        if side.in_use && side.spot.result.is_some() {
            words = if words.is_empty() { "in use".into() } else { format!("{words} · in use") };
        }
        let name = Role::Name.text(&side.name, t.text);
        let wide = controls::width_of(ui, &side.name, Role::Name.weight(500.0));
        ui.add(egui::Label::new(name).truncate());
        if ui.available_width() > t.control_row_height && ui.available_width() > controls::width_of(ui, &words, Role::Hint.weight(400.0)).min(wide) {
            ui.add(egui::Label::new(Role::Hint.text(words, t.text_muted)).truncate());
        }
    }

    fn sizes(&mut self, ui: &mut egui::Ui, number: f32, ratios: [(Option<f32>, &str); 2]) {
        let t = self.t;
        let there = self.v.frame.is_some() && self.sides.iter().any(|side| side.picture.is_ok());
        let zoom = ui.data(|data| data.get_temp::<[f32; 3]>(Id::new(PANEL).with("zoom"))).filter(|_| there);
        let [now, least, most] = zoom.unwrap_or([0.0; 3]);
        let shown = if zoom.is_some() { format!("{:.0} %", now * 100.0) } else { "– %".into() };
        ui.allocate_ui(Vec2::new(number, t.control_height), |ui| {
            ui.set_min_width(number);
            let can = [now > least * 1.001, now < most * 0.999];
            match controls::number_stepper(ui, t, &shown, can, [SMALLER, LARGER]) {
                0 => {}
                step => self.acts.push(Act::Zoom(canvas::KEY_ZOOM_STEP.powi(step))),
            }
        });
        // Between the two, neither is on.
        let mut ratio = self.v.view.zoom.map(|zoom| if zoom == 1.0 { 1.0 } else { 0.0 });
        if ui.add_enabled_ui(there, |ui| controls::segmented(ui, t, "Zoom", &mut ratio, &ratios)).inner.changed() {
            self.acts.push(if ratio.is_some() { Act::Own } else { Act::Fit });
        }
        let mut two = self.sides.len() == 2;
        let compare = controls::pick(ui, t, COMPARE, &mut two, self.partner.err());
        if compare.on_hover_text(COMPARE_ABOUT).clicked() {
            self.acts.push(Act::Compare);
        }
    }

    /// The pictures in `area`. Returns how much they differ at most, once that is known.
    fn pictures(&mut self, ui: &mut egui::Ui, area: Rect, frame: [u32; 2]) -> Option<u8> {
        let t = self.t;
        let gap = t.space_s;
        let two = self.sides.len() == 2;
        let radius = t.tile_radius;
        // Beside or below each other, whichever shows them larger.
        let ratio = frame[1] as f32 / frame[0].max(1) as f32;
        let fits = |place: Vec2| place.x.min(place.y / ratio);
        let half = |along: f32| ((along - gap) / 2.0).max(1.0);
        let (across, down) = (Vec2::new(half(area.width()), area.height()), Vec2::new(area.width(), half(area.height())));
        let places = match (two && self.v.way == Way::Beside, fits(across) >= fits(down)) {
            (false, _) => vec![area],
            (true, true) => vec![Rect::from_min_size(area.min, across), Rect::from_min_size(Pos2::new(area.right() - across.x, area.top()), across)],
            (true, false) => vec![Rect::from_min_size(area.min, down), Rect::from_min_size(Pos2::new(area.left(), area.bottom() - down.y), down)],
        };
        let scale = ui.ctx().pixels_per_point();
        let stage = places.first().map(|place| Stage { place: *place, frame, scale })?;
        let there = self.v.frame.is_some() && self.sides.iter().all(|side| side.picture.is_ok());
        for act in self.v.keys.drain(..) {
            match act {
                Act::Pan(by) => {
                    self.v.view.pan(&stage, by);
                }
                Act::Wipe(by) => self.v.wipe = (self.v.wipe + by).clamp(0.0, 1.0),
                Act::Zoom(_) | Act::Fit | Act::Own => self.acts.push(act),
                Act::Step { .. } | Act::Use { .. } | Act::Tick { .. } | Act::Continue | Act::Compare | Act::Details => {}
            }
        }
        // Those of the row above as well: what they ask for shows in this frame.
        for act in self.acts.iter().filter(|_| there) {
            let middle = stage.place.center();
            match act {
                Act::Zoom(by) => self.v.view.zoom_to(&stage, self.v.view.zoom(&stage) * by, middle),
                Act::Own => self.v.view.own(&stage, middle),
                Act::Fit => self.v.view = View::default(),
                _ => {}
            }
        }
        let mut responses = Vec::with_capacity(places.len());
        for (n, place) in places.iter().enumerate() {
            let (second, stage) = (n == 1, Stage { place: *place, ..stage });
            let response = ui.interact(*place, pane(second), Sense::click_and_drag());
            if there {
                self.moved(ui, &response, &stage);
            }
            if response.has_focus() {
                let filter = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
                ui.memory_mut(|memory| memory.set_focus_lock_filter(response.id, filter));
            }
            // Not in the pass that only measures the window: nothing can have the keyboard there.
            if self.v.takes && response.enabled() {
                self.v.takes = false;
                if self.v.from.is_some() { response.request_focus() } else { crate::focus::quietly(ui.ctx(), response.id) }
            }
            ui.painter().rect_filled(*place, radius, t.prompt_fill);
            responses.push(response);
        }
        let zoom = self.v.view.zoom(&stage);
        let [least, most] = stage.range();
        let told = Id::new(PANEL).with("zoom");
        if ui.data(|data| data.get_temp::<[f32; 3]>(told)) != Some([zoom, least, most]) {
            ui.data_mut(|data| data.insert_temp(told, [zoom, least, most]));
            ui.ctx().request_repaint();
        }
        let mut instead = [const { None::<String> }; 2];
        let readable = self.sides.iter().all(|side| side.picture.is_ok());
        let differs = if readable { self.paint(ui, &places, &stage, &mut instead) } else { None };
        if let Some(Side { picture: Err(what), name, .. }) = self.sides.iter().find(|side| side.picture.is_err()) {
            words(ui, area, &format!("{name} is {what}. Only pictures can be viewed and compared here."), &mut instead[0], t);
        }
        for ((second, response), instead) in [false, true].into_iter().zip(responses).zip(instead) {
            let place = response.rect;
            // The panel's own colour round it takes the picture's corners off.
            let corner = egui::Stroke::new(f32::from(radius) * 0.5, t.panel_fill);
            ui.painter().with_clip_rect(place.intersect(ui.clip_rect())).rect_stroke(place, radius, corner, egui::StrokeKind::Outside);
            ui.painter().rect_stroke(place, radius, egui::Stroke::new(t.stroke_hairline, t.hairline), egui::StrokeKind::Inside);
            if crate::focus::keyboard_focused(ui, &response) {
                crate::focus::paint_ring_inside(ui.painter(), place, f32::from(radius), t);
            }
            let name = [Some(self.said_of(second)), instead].into_iter().flatten().collect::<Vec<_>>().join(". ");
            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, &name));
        }
        if two && self.v.way == Way::Wipe {
            self.wipe(ui, area, frame);
        }
        differs
    }

    /// Drags, clicks, the wheel and a pinch on a picture.
    fn moved(&mut self, ui: &egui::Ui, response: &egui::Response, stage: &Stage) {
        let view = &mut self.v.view;
        if response.dragged() {
            view.pan(stage, response.drag_delta());
        }
        if response.double_clicked()
            && let Some(at) = response.interact_pointer_pos()
        {
            if view.zoom.is_none() { view.own(stage, at) } else { *view = View::default() }
        }
        let more = view.rect(stage).size();
        if more.x > stage.place.width() + 1.0 || more.y > stage.place.height() + 1.0 {
            response.clone().on_hover_and_drag_cursor(if response.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
        }
        if !response.contains_pointer() || ui.ctx().dragged_id().is_some_and(|id| id != response.id) {
            return;
        }
        let (scroll, pinch, at) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.pointer.hover_pos()));
        if let Some(at) = at.filter(|_| scroll != Vec2::ZERO || pinch != 1.0) {
            let left = view.scroll(stage, scroll, pinch, at, self.prefs);
            ui.input_mut(|i| i.smooth_scroll_delta = left);
            ui.ctx().request_repaint();
        }
    }

    /// What a screen reader hears of a picture.
    fn said_of(&self, second: bool) -> String {
        let of = |side: &Side| match side.size {
            Some(size) => format!("{}, {}", side.name, measure(size)),
            None => side.name.clone(),
        };
        match (self.sides.as_slice(), self.v.way) {
            ([a, b], Way::Beside) => format!("{}: {}", if second { "B" } else { "A" }, of(if second { b } else { a })),
            ([a, b], Way::Wipe) => format!("A: {}; B: {}", of(a), of(b)),
            ([a, b], Way::Difference) => format!("Difference between A: {} and B: {}", of(a), of(b)),
            ([only], _) => of(only),
            _ => String::new(),
        }
    }

    /// Draws the pictures at `places`, or writes what there is `instead`. Returns how much they differ at
    /// most, if that is looked at.
    fn paint(&mut self, ui: &egui::Ui, places: &[Rect], stage: &Stage, instead: &mut [Option<String>; 2]) -> Option<u8> {
        let t = self.t;
        let (ctx, frame, assets) = (ui.ctx(), stage.frame, self.session.assets());
        let zoom = self.v.view.zoom(stage);
        let of = |picture: crate::preview::Picture| {
            let asset = self.sides.iter().filter_map(|side| side.picture.as_ref().ok()).find(|asset| crate::preview::Picture::from(*asset) == picture);
            asset.map_or(Err(nodecraft_format::PreviewReadError::Missing), |asset| assets.preview_read(asset))
        };
        let clipped = |place: Rect| ui.painter().with_clip_rect(place.intersect(ui.clip_rect()));
        // What of the frame is on the screen, in its own pixels.
        let sight = |place: Rect, rect: Rect| {
            let shown = place.intersect(rect);
            let scale = Vec2::new(frame[0] as f32, frame[1] as f32) / rect.size();
            Rect::from_min_max(((shown.min - rect.min) * scale).to_pos2(), ((shown.max - rect.min) * scale).to_pos2())
        };
        const LOADING: &str = "Loading the picture…";
        if let ([Side { picture: Ok(a), .. }, Side { picture: Ok(b), .. }], Way::Difference) = (self.sides.as_slice(), self.v.way) {
            // Neither can be fitted onto the other before both sizes are known.
            if self.sides.iter().any(|side| side.size.is_none()) {
                let why = self.sides.iter().find_map(|side| side.unknown).unwrap_or("Comparing…");
                words(ui, stage.place, why, &mut instead[0], t);
                return None;
            }
            let rect = self.v.view.rect(stage);
            let gain = if self.v.bright { BRIGHTER } else { 1 };
            let drawn = self.sides.iter().all(Side::drawn);
            let look = crate::loupe::Look { first: a.into(), second: Some((b.into(), gain)), frame, drawn };
            let shown = self.v.loupe.show(ctx, look, sight(stage.place, rect), zoom, of);
            stage::paint(&clipped(stage.place), rect, frame, &shown, None);
            match shown.whole {
                Ok(None) => words(ui, stage.place, "Comparing…", &mut instead[0], t),
                Err(why) => words(ui, stage.place, why, &mut instead[0], t),
                Ok(Some(_)) => {}
            }
            return shown.most;
        }
        let (wipe, mut letters) = (self.v.wipe, Vec::new());
        for (n, side) in self.sides.iter().enumerate() {
            let Ok(asset) = &side.picture else { continue };
            let place = places.get(n).copied().unwrap_or(stage.place);
            let stage = Stage { place, ..*stage };
            let rect = self.v.view.rect(&stage);
            // Each has its own side of the wipe: what one can see through one shows nothing of the other.
            let clip = match (self.sides.len(), self.v.way, n) {
                (2, Way::Wipe, 0) => place.with_max_x(wipe_at(place, rect, wipe)),
                (2, Way::Wipe, _) => place.with_min_x(wipe_at(place, rect, wipe)),
                _ => place,
            };
            let instead = &mut instead[usize::from(places.len() > 1 && n == 1)];
            if self.sides.len() == 2 {
                letters.push((clip, n == 1));
            }
            if side.size.is_none() {
                words(ui, clip, side.unknown.unwrap_or(LOADING), instead, t);
                continue;
            }
            let look = crate::loupe::Look { first: asset.into(), second: None, frame, drawn: side.drawn() };
            let shown = self.v.loupe.show(ctx, look, sight(place, rect), zoom, of);
            let small = side.small(frame);
            stage::paint(&clipped(clip), rect, frame, &shown, small);
            // Without a small copy there may still be the picture itself, so that has the last word.
            match (shown.whole, small) {
                (Ok(Some(_)), _) | (_, Some(_)) => {}
                (Err(why), None) => words(ui, clip, why, instead, t),
                (Ok(None), None) => words(ui, clip, LOADING, instead, t),
            }
        }
        for (clip, second) in letters {
            letter(ui, clip, second, places.len() == 1, t);
        }
        None
    }

    /// The line between two pictures, which the pointer and the arrow keys move.
    fn wipe(&mut self, ui: &mut egui::Ui, area: Rect, frame: [u32; 2]) {
        let t = self.t;
        let scale = ui.ctx().pixels_per_point();
        let rect = self.v.view.rect(&Stage { place: area, frame, scale });
        let grip = |at: f32| {
            Rect::from_center_size(Pos2::new(at, area.center().y), Vec2::new(t.min_target, area.height())).intersect(area.expand2(Vec2::new(t.min_target, 0.0)))
        };
        let response = ui.interact(grip(wipe_at(area, rect, self.v.wipe)), wipe_id(), Sense::click_and_drag());
        let response = response.on_hover_and_drag_cursor(egui::CursorIcon::ResizeHorizontal);
        let span = area.intersect(rect);
        // Also from outside the window it stays at an end.
        if response.dragged()
            && let Some(at) = response.interact_pointer_pos().filter(|at| at.x.is_finite())
        {
            self.v.wipe = ((at.x - span.left()) / span.width().max(1.0)).clamp(0.0, 1.0);
        }
        {
            use egui::accesskit::Action;
            let by = ui.input(|i| {
                let asked = |action| i.num_accesskit_action_requests(response.id, action) as f32;
                asked(Action::Increment) - asked(Action::Decrement)
            });
            self.v.wipe = (self.v.wipe + by * KEY_WIPE[1]).clamp(0.0, 1.0);
            let share = f64::from((self.v.wipe * 100.0).round());
            response.widget_info(|| egui::WidgetInfo::slider(true, share, "Wipe between A and B"));
            ui.ctx().accesskit_node_builder(response.id, |node| {
                node.set_min_numeric_value(0.0);
                node.set_max_numeric_value(100.0);
                node.add_action(Action::Increment);
                node.add_action(Action::Decrement);
            });
        }
        if response.has_focus() {
            let filter = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
            ui.memory_mut(|memory| memory.set_focus_lock_filter(response.id, filter));
        }
        let at = wipe_at(area, rect, self.v.wipe);
        let painter = ui.painter().with_clip_rect(area.expand2(Vec2::new(t.min_target, 0.0)).intersect(ui.clip_rect()));
        // Light on dark, to be seen on any picture.
        for (width, color) in [(t.stroke_strong * 2.0, t.chip_fill), (t.stroke_medium, t.chip_text)] {
            painter.vline(at, area.y_range(), egui::Stroke::new(width, color));
        }
        let knob = Rect::from_center_size(Pos2::new(at, area.center().y), Vec2::splat(t.min_target));
        painter.circle(knob.center(), knob.width() / 2.0, t.chip_fill, egui::Stroke::new(t.stroke_medium, t.chip_text));
        for (icon, by) in [(Icon::Left, -0.25), (Icon::Right, 0.25)] {
            let place = Rect::from_center_size(knob.center() + Vec2::new(knob.width() * by, 0.0), Vec2::splat(t.icon_small_size));
            icon.paint(ui.ctx(), &painter, place, t.chip_text, t);
        }
        crate::focus::ring_if_focused(ui, &painter, &response, knob, knob.width() / 2.0, 1.0, t);
    }

    /// What A and B are, and a way to another one of each.
    fn captions(&mut self, ui: &mut egui::Ui) {
        let t = self.t;
        ui.spacing_mut().item_spacing.y = 0.0;
        for (n, side) in self.sides.iter().enumerate() {
            let (second, letter) = (n == 1, if n == 1 { "B" } else { "A" });
            let size = side.size.map(measure).unwrap_or_default();
            let hint = match (side.in_use && side.spot.result.is_some(), size.is_empty()) {
                (true, true) => "in use".into(),
                (true, false) => format!("{size} · in use"),
                _ => size,
            };
            let say = format!("{letter}: {}", side.name);
            let entry = Entry { picture: Some(Tile::Letter(letter)), name: &side.name, say: Some(&say), hint: &hint, whole: false };
            let acts = &mut self.acts;
            entry.show(ui, t, |ui| {
                let use_it = format!("Use this result, {letter}");
                if self.edits
                    && !side.in_use
                    && side.spot.result.is_some()
                    && controls::button("Use this result").name(&use_it).size(Size::Card).show(ui, t).clicked()
                {
                    acts.push(Act::Use { second });
                }
                if side.beside.contains(&true) {
                    for (by, icon, age, can) in [(1, Icon::Right, "Newer", side.beside[1]), (-1, Icon::Left, "Older", side.beside[0])] {
                        let why = if by > 0 { "Its card has no newer picture" } else { "Its card has no older picture" };
                        let name = format!("{age} result for {letter}");
                        if controls::tool_button(ui, t, icon, &name, None, "Compare with another result of its card", (!can).then_some(why)).clicked() {
                            acts.push(Act::Step { second, by });
                        }
                    }
                }
            });
        }
        ui.spacing_mut().item_spacing.y = t.space_s;
    }

    /// Boxes to choose what is shown, to go on with several results at once.
    fn ticks(&mut self, ui: &mut egui::Ui) {
        const ABOUT: &str = "Tick the results you like, then go on with all of them at once";
        let t = self.t;
        let two = self.sides.len() == 2;
        // One picture is nothing to choose from.
        let several = two || self.sides.iter().any(|side| side.beside.contains(&true));
        if !self.chooses || !(several || !self.choosing.picks.is_empty()) || self.sides.iter().all(|side| side.value.is_none()) {
            return;
        }
        let (sides, choosing, acts) = (&self.sides, self.choosing, &mut self.acts);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(t.space_m, t.space_s);
            ui.spacing_mut().interact_size.y = t.card_row_height;
            for (n, side) in sides.iter().enumerate() {
                let Some(value) = &side.value else { continue };
                let second = n == 1;
                let (words, key) = match (two, second) {
                    (false, _) => ("Choose this one", "T"),
                    (true, false) => ("Choose A", "Shift+T"),
                    (true, true) => ("Choose B", "T"),
                };
                let mut on = choosing.picks.contains(value);
                let why_not = if on { None } else { choosing.full() };
                let tick = controls::pick(ui, t, words, &mut on, why_not);
                tick.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, why_not.is_none(), on, format!("{words}: {}", side.name)));
                if tick.on_hover_text(format!("{ABOUT} ({key})")).changed() {
                    acts.push(Act::Tick { second });
                }
            }
            if !choosing.picks.is_empty() && choosing.onward().size(Size::Card).show(ui, t).on_hover_text(choose::ABOUT).clicked() {
                acts.push(Act::Continue);
            }
        });
        if let Some(why) = choosing.why_not.as_deref().filter(|_| !choosing.picks.is_empty()) {
            crate::feedback::remark(ui, t, crate::feedback::Tone::Warning, why);
        }
    }

    /// What to know about the comparison itself.
    fn remarks(&mut self, ui: &mut egui::Ui, most: Option<u8>) {
        let t = self.t;
        let mut say = Vec::new();
        let [Side { picture: Ok(a), size: first, .. }, Side { picture: Ok(b), size: second, .. }] = self.sides.as_slice() else { return };
        let sizes = [*first, *second];
        let same = crate::preview::Picture::from(a) == b.into();
        // Shown smaller as a whole, where a faint difference averages out.
        let scaled = sizes.iter().flatten().flatten().any(|side| *side > crate::loupe::WHOLE_EDGE);
        if same {
            say.push("Both are the same picture.".to_owned());
        } else if self.v.way == Way::Difference {
            match most {
                Some(0) if scaled => say.push("No difference can be seen at this size. Zoom in to look closer.".to_owned()),
                Some(0) => say.push("No difference in any colour.".to_owned()),
                Some(most) => say.push(format!("The lighter, the more they differ: {} % at most.", (u32::from(most) * 100).div_ceil(255))),
                None => {}
            }
        }
        if let [Some(a), Some(b)] = sizes
            && a != b
        {
            let [across, down] = [0, 1].map(|n| u64::from(a[n]) * u64::from(b[1 - n]));
            // A pixel more or less from rounding is no other shape.
            let alike = across.abs_diff(down) <= u64::from(a[0].max(a[1]).max(b[0]).max(b[1]));
            say.push(
                if alike { "They differ in size, so the smaller one is enlarged." } else { "They differ in shape, so each is shown as large as fits." }
                    .to_owned(),
            );
        }
        if [a, b].iter().any(|asset| asset.mime.essence() == "image/gif") {
            say.push("Of an animated picture, the first frame is compared.".into());
        }
        let brighter = self.v.way == Way::Difference && !same && (scaled || most != Some(0));
        if !say.is_empty() || brighter {
            ui.add_space(t.space_xs);
        }
        if !say.is_empty() {
            controls::note(ui, t, &say.join(" "));
        }
        if brighter {
            controls::checkbox(ui, t, "Show small differences brighter", &mut self.v.bright);
        }
    }

    /// Which recorded settings differ.
    fn settings(&mut self, ui: &mut egui::Ui) {
        let t = self.t;
        let differences = self.v.told.as_ref().map(|told| told.differences.as_deref());
        let count = differences.and_then(Result::ok).map_or(0, <[_]>::len);
        controls::section_head(ui, t, "Settings that differ", &if count > 0 { count.to_string() } else { String::new() });
        let found = match differences {
            None => return drop(controls::note(ui, t, "An imported picture has no recorded settings.")),
            Some(Err(why)) => return drop(controls::note(ui, t, why)),
            Some(Ok([])) => return drop(controls::note(ui, t, "None: both were made with the same settings.")),
            Some(Ok(found)) => found,
        };
        if self.roomy {
            // The pictures keep most of the room.
            let height = (self.room * 0.25).max(t.control_row_height * 2.0);
            crate::floating::scrolled(ui, height, t, |ui| rows(ui, found, t));
        } else {
            rows(ui, found, t);
        }
    }
}

/// Where the wipe is on the screen: `part` of the way over what can be seen of a picture at `rect`.
fn wipe_at(area: Rect, rect: Rect, part: f32) -> f32 {
    let span = area.intersect(rect);
    egui::lerp(span.left()..=span.right().max(span.left()), part)
}

/// A sentence in the middle of `place`, which `said` keeps for the picture's name.
fn words(ui: &egui::Ui, place: Rect, text: &str, said: &mut Option<String>, t: &Tokens) {
    *said = Some(said.take().map_or_else(|| text.to_owned(), |before| format!("{before}. {text}")));
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), FontId::proportional(t.body_size), t.text_muted, (place.width() - t.space_m * 2.0).max(1.0));
    job.halign = egui::Align::Center;
    let words = ui.ctx().fonts_mut(|fonts| fonts.layout_job(job));
    let at = Pos2::new(place.center().x, place.center().y - words.size().y / 2.0);
    ui.painter().with_clip_rect(place.intersect(ui.clip_rect())).galley(at, words, t.text_muted);
}

/// "A" or "B" in the corner of its picture: of the right one at the right when both are in one place.
fn letter(ui: &egui::Ui, place: Rect, second: bool, shared: bool, t: &Tokens) {
    let side = Vec2::splat(t.min_target);
    let inset = place.shrink(t.space_s);
    if inset.width() < side.x || inset.height() < side.y {
        return;
    }
    let at = if second && shared { inset.right_top() - Vec2::new(side.x, 0.0) } else { inset.min };
    let chip = Rect::from_min_size(at, side);
    ui.painter().rect_filled(chip, t.tile_radius, t.chip_fill);
    let font = Role::Name.format(t.chip_text).font_id;
    ui.painter().text(chip.center(), egui::Align2::CENTER_CENTER, if second { "B" } else { "A" }, font, t.chip_text);
}

/// One row for each setting: what it is, and what it was for each of the two.
fn rows(ui: &mut egui::Ui, found: &[Difference], t: &Tokens) {
    let width = ui.available_width();
    let gap = t.space_m;
    let columns = width >= t.card_width * 1.2;
    let name = if columns { width * 0.24 } else { width };
    let value = if columns { ((width - name - gap * 2.0) / 2.0).max(1.0) } else { width };
    for difference in found {
        let [a, b] = apart(difference.first.as_deref(), difference.second.as_deref(), WORDS[0]);
        let cell = |ui: &egui::Ui, before: &str, text: &str, wide: f32| {
            let mut job = egui::text::LayoutJob::single_section(before.to_owned(), Role::Hint.format(t.text_muted));
            job.append(text, 0.0, Role::Hint.format(t.text));
            job.wrap = egui::text::TextWrapping { max_width: wide, max_rows: LINES, ..Default::default() };
            ui.ctx().fonts_mut(|fonts| fonts.layout_job(job))
        };
        let cells = [cell(ui, &difference.label, "", name), cell(ui, "A  ", &a, value), cell(ui, "B  ", &b, value)];
        let tall = cells.iter().map(|cell| cell.size().y);
        let height = if columns { tall.fold(0.0, f32::max) } else { tall.sum() };
        let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height.max(t.min_target)), Sense::hover());
        let mut at = rect.min;
        let cut = cells.iter().any(|cell| cell.elided);
        for (n, cell) in cells.into_iter().enumerate() {
            let next = if columns { Vec2::new(if n == 0 { name } else { value } + gap, 0.0) } else { Vec2::new(0.0, cell.size().y) };
            ui.painter().galley(at, cell, t.text);
            at += next;
        }
        let say = |[a, b]: [String; 2]| format!("{}\nA: {a}\nB: {b}", difference.label);
        let long = || say(apart(difference.first.as_deref(), difference.second.as_deref(), WORDS[1]));
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, long().replace('\n', ", ")));
        if cut {
            response.on_hover_ui(|ui| {
                ui.set_max_width(t.tooltip_width);
                ui.label(long());
            });
        }
    }
}

/// Two texts of at most `most` characters, from shortly before where they begin to differ.
fn apart(a: Option<&str>, b: Option<&str>, most: usize) -> [String; 2] {
    let [a_text, b_text] = [a, b].map(|text| text.unwrap_or("Not set"));
    let same = a_text.chars().zip(b_text.chars()).take_while(|(a, b)| a == b).count();
    let from = if same > most / 4 { same.saturating_sub(20) } else { 0 };
    [a_text, b_text].map(|text| {
        let mut rest = text.chars().skip(from);
        let mut shown: String = if from > 0 { "…".into() } else { String::new() };
        shown.extend(rest.by_ref().take(most));
        if rest.next().is_some() {
            shown.push('…');
        }
        shown
    })
}

#[cfg(test)]
#[path = "viewer_tests.rs"]
pub(in crate::app) mod tests;
