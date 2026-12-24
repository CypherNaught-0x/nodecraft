//! The results in the form: which one is looked at, piece by piece, and what there is to show of it. It
//! is shown and played by what shows and plays it on the canvas, with a player of the form's own, so
//! that closing the form or going on to another result ends it.
use crate::app::{NodeCraftApp, run_pictures::RunPictures};
use crate::audio::AudioView;
use crate::mesh_view::{MeshPreview, MeshView};
use crate::preview::{Preview, Previews};
use crate::video::VideoView;
use egui::Vec2;
use nodecraft_engine::export_leaves::{Budget, iter};
use nodecraft_engine::split::preview_image;
use nodecraft_graph::{Generation, Node, Port};
use nodecraft_types::{AssetRef, GenerationId, NodeId, Value};
use serde_json::json;

/// Who plays in the form: no card has this id, so a card of the canvas never plays on with it.
pub(in crate::app) const PLAYER: NodeId = NodeId::from_bytes(*b"nodecraft.stage\0");

/// What of the results is looked at. View state.
#[derive(Default)]
pub(super) struct Stage {
    /// Another result than the one in use, once it was chosen here.
    looked: Option<GenerationId>,
    /// Which of its pieces. It stays when another result is chosen, to see the same piece of each.
    at: usize,
    shown: Option<(GenerationId, usize)>,
    /// The result in use and the newest one, as last seen.
    known: Option<[Option<GenerationId>; 2]>,
    /// It ran in the last frame.
    live: bool,
    /// A run of it was accepted over the form, and nothing is seen of that yet.
    awaits: bool,
    /// The result is to be scrolled to.
    pub(super) reveal: bool,
    pub(super) mesh: MeshView,
    /// The pictures of a run that is going on.
    pub(super) sketches: RunPictures,
    /// What a batch calls the items of a result, as of a document revision.
    names: Option<(u64, GenerationId, Vec<String>)>,
}

impl Stage {
    pub(super) fn await_run(&mut self, begins: bool) {
        self.awaits = begins;
    }

    /// Looks at another result of the node.
    pub(super) fn look_at(&mut self, result: GenerationId) {
        (self.looked, self.reveal) = (Some(result), true);
    }

    /// Goes to piece `at` of the result.
    pub(super) fn go_to(&mut self, at: usize) {
        self.at = at;
    }

    /// The result looked at: the one chosen here, else the one in use, else the newest.
    pub(super) fn result<'a>(&self, node: &'a Node) -> Option<&'a Generation> {
        let of = |id: Option<GenerationId>| id.and_then(|id| node.history.iter().find(|result| result.id == id));
        of(self.looked).or_else(|| of(node.active)).or(node.history.last())
    }

    /// Goes on to what a run made since. True when what played has to stop: something else is shown now,
    /// or a run has begun.
    pub(super) fn follow(&mut self, node: &Node, live: bool) -> bool {
        let known = [node.active, node.history.last().map(|result| result.id)];
        let new = self.known.replace(known).is_some_and(|before| before != known);
        if new {
            self.looked = None;
        }
        let ran = std::mem::replace(&mut self.live, live);
        let begun = live && !ran;
        if new || begun {
            self.reveal |= std::mem::take(&mut self.awaits);
        }
        let result = self.result(node);
        self.at = self.at.min(result.map_or(0, |result| pieces(node, result).len()).saturating_sub(1));
        let shown = result.map(|result| (result.id, self.at));
        let other = self.shown != shown;
        if other {
            self.shown = shown;
            self.mesh = MeshView::default();
        }
        other || begun
    }

    /// What the batch calls item `fan` of the result looked at.
    fn item_name(&self, result: GenerationId, fan: usize) -> Option<&str> {
        let (_, of, names) = self.names.as_ref()?;
        names.get(fan).filter(|name| *of == result && !name.is_empty()).map(String::as_str)
    }
}

/// One value of a result, and where it stands there.
#[derive(Clone, Copy)]
pub(super) struct Piece<'a> {
    pub value: &'a Value,
    /// The output it came from; none when the node has other outputs by now.
    pub port: Option<&'a Port>,
    pub item: Option<usize>,
    /// The item of a batch it is of.
    pub fan: Option<usize>,
}

impl Piece<'_> {
    pub fn asset(&self) -> Option<&AssetRef> {
        if let Value::Media(asset) = self.value { Some(asset) } else { None }
    }

    pub fn port_name(&self) -> Option<String> {
        self.port.map(|port| port.name.clone())
    }
}

/// Every value of `result`, over all its outputs, as far as one is gone through.
pub(super) fn pieces<'a>(node: &'a Node, result: &'a Generation) -> Vec<Piece<'a>> {
    let matches = node.outputs.len() == result.outputs.len();
    let mut budget = Budget::default();
    let mut all = Vec::new();
    for (n, value) in result.outputs.iter().enumerate() {
        for leaf in iter(value, !result.items.is_empty(), &mut budget) {
            let Ok(leaf) = leaf else { return all };
            all.push(Piece { value: leaf.value, port: node.outputs.get(n).filter(|_| matches), item: leaf.item, fan: leaf.fan });
        }
    }
    all
}

/// What piece `piece` is called among those of its result: its output, and the item it is of.
pub(super) fn piece_name(stage: &Stage, node: &Node, result: GenerationId, piece: &Piece<'_>) -> String {
    let port = piece.port.filter(|_| node.outputs.len() > 1).map(|port| crate::text_preview::readable(&port.name));
    let item = piece.fan.map(|fan| stage.item_name(result, fan).map_or_else(|| format!("Item {}", fan.saturating_add(1)), str::to_owned));
    [port, item].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// What a value is to a person.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Picture,
    Video,
    Sound,
    Model,
    Pdf,
    Text,
    Other,
    /// A file nothing here can show.
    File,
}

impl Kind {
    pub fn of(value: &Value) -> Self {
        let asset = match value {
            Value::Text(_) => return Self::Text,
            Value::Media(asset) => asset,
            _ => return Self::Other,
        };
        let mime = asset.mime.essence();
        if preview_image(value).is_some() {
            return Self::Picture;
        }
        match mime.split('/').next() {
            Some("video") => Self::Video,
            Some("audio") => Self::Sound,
            _ if nodecraft_media::MeshFormat::from_mime(mime).is_some() => Self::Model,
            _ if mime == "application/pdf" => Self::Pdf,
            _ => Self::File,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Picture => "Picture",
            Self::Video => "Video",
            Self::Sound => "Sound",
            Self::Model => "3D model",
            Self::Pdf => "PDF",
            Self::Text => "Text",
            Self::Other => "Value",
            Self::File => "File",
        }
    }

    /// The same within a sentence.
    pub fn said(self) -> &'static str {
        match self {
            Self::Picture => "picture",
            Self::Video => "video",
            Self::Sound => "sound",
            Self::Text => "text",
            Self::Other => "value",
            Self::File => "file",
            Self::Model | Self::Pdf => self.word(),
        }
    }

    pub fn icon(self) -> crate::icons::Icon {
        use crate::icons::Icon;
        match self {
            Self::Picture => Icon::Image,
            Self::Video => Icon::Video,
            Self::Sound => Icon::Audio,
            Self::Model => Icon::Mesh,
            Self::Pdf => Icon::Document,
            Self::Text | Self::Other => Icon::Text,
            Self::File => Icon::File,
        }
    }
}

/// What there is to show of the piece looked at.
pub(super) enum Loaded {
    /// A picture, or the first page of a PDF.
    Picture(Preview),
    Video(VideoView),
    Sound(AudioView),
    Model(MeshPreview),
    /// Its text, a value or a file: all of it is in the project.
    Plain,
}

impl Loaded {
    /// Why it can't be shown, when it can't.
    pub fn trouble(&self) -> Option<&'static str> {
        match self {
            Self::Picture(Preview::Unavailable(why)) | Self::Video(VideoView::Unavailable(why)) | Self::Sound(AudioView::Unavailable(why)) => Some(why),
            Self::Model(MeshPreview::Unavailable(why)) => Some(why),
            _ => None,
        }
    }
}

pub(super) struct Shown {
    pub at: usize,
    pub loaded: Loaded,
    /// Its file isn't in the project any more.
    pub gone: bool,
}

/// Where the pictures of tiles come from.
pub(super) struct Media<'a> {
    pub assets: &'a nodecraft_format::AssetStore,
    pub previews: &'a mut Previews,
    pub videos: &'a mut crate::video::Videos,
    pub gpu: bool,
}

impl Media<'_> {
    /// A small picture of `value`, where it has one.
    pub fn small(&mut self, ctx: &egui::Context, value: &Value, side: f32) -> Option<Preview> {
        let Value::Media(asset) = value else { return None };
        let edge = side * ctx.pixels_per_point();
        let assets = self.assets;
        match Kind::of(value) {
            Kind::Picture | Kind::Pdf => Some(self.previews.request_asset(ctx, asset.hash, edge, || assets.preview_read(asset))),
            Kind::Video => {
                let (texture, size) = self.videos.still(ctx, asset, edge, || assets.preview_read(asset)).1?;
                Some(Preview::Ready { texture, size, source_size: size, mean: egui::Color32::TRANSPARENT, developed: 1.0 })
            }
            _ => None,
        }
    }
}

/// All the form says about the results.
pub(super) struct Results<'a> {
    pub node: &'a Node,
    pub shown: Option<Shown>,
    pub said: &'a crate::card::states::Status,
    /// What the run it tells about has made.
    pub made: &'a [GenerationId],
    /// The picture a run sent of what it is making.
    pub picture: Option<&'a nodecraft_engine::run_jobs::PicturePreview>,
    /// Why nothing can be changed here.
    pub locked: Option<&'a str>,
}

impl NodeCraftApp {
    /// Ends what plays in the form.
    pub(super) fn hush_stage(&mut self) {
        self.videos.retain(|id| id != PLAYER);
        self.audios.retain(|id| id != PLAYER);
    }

    /// Why the results can't be used or sent to the canvas by who has this window.
    pub(super) fn locked(&self, node: &Node) -> Option<String> {
        let refused = || self.session.enabled("node.title", &json!({"canvas": self.canvas, "id": node.id, "title": "x"})).err();
        let edits = self.session.access().role.edits();
        (!edits).then(|| refused().map_or_else(|| "This share link doesn't let you change the project".into(), |why| crate::palette::sentence(&why.message)))
    }

    /// Reads what a batch calls the items of the result looked at, once for each state of the project.
    pub(super) fn name_items(&self, stage: &mut Stage, node: &Node) {
        let Some(result) = stage.result(node).filter(|result| !result.items.is_empty()) else { return };
        let revision = self.session.revision();
        if stage.names.as_ref().is_some_and(|(at, of, _)| *at == revision && *of == result.id) {
            return;
        }
        let canvases = self.session.document().canvases();
        // The review is of the result in use.
        let mut one = node.active_only();
        (one.history, one.active) = (vec![result.clone()], Some(result.id));
        let review = canvases.get(&self.canvas).and_then(|canvas| crate::app::batch_review::review(canvases, canvas, self.session.kinds(), &one));
        let names = review.map_or_else(Vec::new, |review| (0..review.items.len()).map(|n| review.labels(n).join(" · ")).collect());
        stage.names = Some((revision, result.id, names));
    }

    /// Loads what is looked at, to be shown `room` large at most.
    pub(super) fn shown(&mut self, ctx: &egui::Context, stage: &Stage, node: &Node, room: Vec2) -> Option<Shown> {
        let result = stage.result(node)?;
        let all = pieces(node, result);
        let piece = all.get(stage.at)?;
        let edge = room.max_elem() * ctx.pixels_per_point();
        let assets = self.session.assets();
        let loaded = match (Kind::of(piece.value), piece.asset()) {
            (Kind::Picture | Kind::Pdf, Some(asset)) => Loaded::Picture(self.previews.request_page(ctx, asset.hash, 0, edge, || assets.preview_read(asset))),
            (Kind::Video, Some(asset)) => {
                let view = self.videos.view(ctx, PLAYER, asset, edge, || assets.preview_read(asset));
                let (playing, at) = if let VideoView::Frame { playing, position_us, .. } = &view { (*playing, *position_us) } else { (false, 0) };
                self.audios.follow(ctx, PLAYER, asset, playing, at, || assets.preview_read(asset));
                Loaded::Video(view)
            }
            (Kind::Sound, Some(asset)) => Loaded::Sound(self.audios.view(ctx, PLAYER, asset, || assets.preview_read(asset))),
            (Kind::Model, Some(asset)) => Loaded::Model(self.meshes.request(ctx, asset, || assets.preview_read(asset))),
            _ => Loaded::Plain,
        };
        let gone = piece.asset().is_some_and(|asset| !assets.contains(&asset.hash));
        Some(Shown { at: stage.at, loaded, gone })
    }
}
