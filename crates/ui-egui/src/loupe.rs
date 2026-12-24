//! Pictures as the viewer shows them: large, sharp at any zoom, one beside the other or as the
//! difference of two, within a fixed amount of memory whatever their size.
//!
//! A look at a picture has two textures at most: the whole of it, no more than [`WHOLE_EDGE`] on a
//! side, and once that is too coarse for the zoom, the part in sight with some room round it, as sharp
//! as the screen needs and at most [`PART_PIXELS`]. A part stays until another one is needed: zooming
//! and panning ask for one only when what they show isn't in it.
//!
//! One thread reads, decodes and scales, one piece at a time. It keeps the pixels it decoded last, up
//! to [`KEEP_BYTES`], so that moving about in a picture doesn't decode it again; a larger one is
//! decoded for each part, never for each frame. What nobody looks at any more is stopped and dropped.
//! A browser has no such thread: small enough pictures are worked on at once, larger ones say so.
//!
//! What this bounds is about 100 MB of textures and [`KEEP_BYTES`] of pixels. The decoder's
//! own memory while it works on one picture has its limits in `nodecraft_media::Limits`.
use crate::preview::Picture;
use egui::{Color32, ColorImage, Pos2, Rect, TextureHandle, TextureOptions, Vec2};
use nodecraft_format::{PreviewAssetRead, PreviewReadError, asset_source::TransferCancel};
use nodecraft_media::{Limits, Thumbnail, decode_image, decode_image_in_srgb, fit_within};
use std::sync::Arc;

/// The longest side of the texture that holds a whole picture.
pub const WHOLE_EDGE: u32 = 2048;
/// The longest side of the texture that holds a part of one, and the most pixels it has: a little more
/// than a 4K screen.
pub const PART_EDGE: u32 = 4096;
pub const PART_PIXELS: u64 = 8 * 1024 * 1024;
/// Decoded pixels kept for the next part: two pictures of 16 megapixels.
pub const KEEP_BYTES: usize = 128 * 1024 * 1024;
/// How many pictures are looked at at once.
pub const MAX_LOOKS: usize = 2;
/// What the textures of all looks take at most.
#[cfg(test)]
pub const MAX_TEXTURE_BYTES: usize = MAX_LOOKS * (WHOLE_EDGE as usize * WHOLE_EDGE as usize + PART_PIXELS as usize) * 4;
/// A side no picture has, so that a wrong number in a file can't overflow anything here.
const MAX_SIDE: u32 = 1 << 20;
/// Seconds until something that may be there by then is asked for again.
const AGAIN_SECS: f64 = 1.0;
/// Parts begin and end on multiples of this many of their own pixels.
const GRID: u32 = 64;
/// How often a thread that died is started again.
#[cfg(not(target_arch = "wasm32"))]
const MAX_RESTARTS: u32 = 3;
/// How many pictures' sizes are remembered.
const MAX_SIZES: usize = 64;
/// The largest file a browser works on while the page waits.
#[cfg(any(test, target_arch = "wasm32"))]
const INLINE_BYTES: u64 = 16 * 1024 * 1024;

/// What is looked at: a picture, or how much two differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    pub first: Picture,
    /// The one it is compared with, and how many times brighter than it is their difference is shown.
    pub second: Option<(Picture, u8)>,
    /// The size the pictures are shown at: each is fitted into it, in the middle.
    pub frame: [u32; 2],
    /// It is drawn from shapes, so it has more to show than the pixels of the frame.
    pub drawn: bool,
}

/// Part of a look's frame, and the size of its texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Part {
    from: [u32; 2],
    size: [u32; 2],
    out: [u32; 2],
    /// It is there for the whole picture, however far it is zoomed.
    whole: bool,
}

impl Part {
    fn rect(self) -> Rect {
        let [x, y] = self.from.map(|side| side as f32);
        let [w, h] = self.size.map(|side| side as f32);
        Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h))
    }

    /// How many texture pixels one of the frame has.
    fn density(self) -> f32 {
        self.out[0] as f32 / self.size[0].max(1) as f32
    }
}

/// What can be drawn of a look now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    /// All of the frame. An error says why there is no picture.
    pub whole: Result<Option<egui::TextureId>, &'static str>,
    /// A sharper part of it, to be drawn over that.
    pub part: Option<(egui::TextureId, Rect)>,
    /// The largest difference between two pictures, of 255, in what there is of them: a small one may
    /// show only in a part of a large picture.
    pub most: Option<u8>,
}

/// The frame pictures of `sizes` are shown in together: as wide as the widest and as high as the highest,
/// so that none is made smaller for the other and loses what it shows.
pub fn frame_of(sizes: impl IntoIterator<Item = [u32; 2]>) -> Option<[u32; 2]> {
    sizes.into_iter().reduce(|[w, h], [wide, high]| [w.max(wide), h.max(high)])
}

/// Where a picture of `size` stands in `frame`: as large as fits, in the middle, its corner on a whole
/// pixel, so that one in its own size keeps its own pixels.
pub fn placed(size: [u32; 2], frame: [u32; 2]) -> Rect {
    let [size, frame] = [size, frame].map(|[w, h]| Vec2::new(w.max(1) as f32, h.max(1) as f32));
    let size = size * (frame.x / size.x).min(frame.y / size.y);
    Rect::from_min_size(((frame - size) / 2.0).floor().max(Vec2::ZERO).to_pos2(), size)
}

struct Fault {
    why: &'static str,
    /// It may work in a moment.
    again: bool,
}

const BROKEN: Fault = Fault { why: "This picture can't be shown", again: false };

fn fault(reason: PreviewReadError) -> Fault {
    use PreviewReadError as E;
    let (why, again) = match reason {
        E::Missing => ("This picture's data is missing", true),
        E::TooLarge => ("This picture is too large to show here", false),
        E::Corrupt => ("This picture's data is damaged", false),
        E::Busy | E::Cancelled | E::Unavailable | E::Unreadable | E::Capacity => ("This picture can't be read right now", true),
    };
    Fault { why, again }
}

struct Texture {
    handle: TextureHandle,
    part: Part,
    most: Option<u8>,
}

struct Seen {
    look: Look,
    whole: Option<Texture>,
    part: Option<Texture>,
    /// Why the last piece didn't come, and when it is worth asking for again.
    fault: Option<(&'static str, f64)>,
    /// Asked for in this frame.
    used: bool,
}

/// How large a picture is, read from the picture itself.
struct Measured {
    picture: Picture,
    size: Option<[u32; 2]>,
    /// Why that can't be told, and when it is worth trying again.
    fault: Option<(&'static str, f64)>,
    /// Asked for in this frame.
    used: bool,
}

/// What the thread is asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Want {
    /// How large a picture is. Its pixels are decoded for that, and kept for its first piece.
    Size(Picture),
    Piece(Look, Part),
}

struct Job {
    want: Want,
    sources: Vec<PreviewAssetRead>,
    cancel: TransferCancel,
}

struct Made {
    /// How large the pictures it is made of really are.
    sizes: Vec<(Picture, [u32; 2])>,
    image: Option<ColorImage>,
    most: Option<u8>,
}

/// The pictures looked at. One for the app.
#[derive(Default)]
pub struct Loupe {
    looks: Vec<Seen>,
    /// The size of what was looked at, the last one asked for at the end.
    sizes: Vec<Measured>,
    /// What is being made.
    busy: Option<(Want, TransferCancel)>,
    #[cfg(not(target_arch = "wasm32"))]
    worker: Option<worker::Worker>,
    #[cfg(not(target_arch = "wasm32"))]
    restarts: u32,
    #[cfg(target_arch = "wasm32")]
    maker: Maker,
}

impl Loupe {
    /// Takes in what was made since the last frame. Call it before [`Self::size`] and [`Self::show`].
    pub fn begin(&mut self, ctx: &egui::Context) {
        self.looks.iter_mut().for_each(|seen| seen.used = false);
        self.sizes.iter_mut().for_each(|size| size.used = false);
        #[cfg(not(target_arch = "wasm32"))]
        {
            use std::sync::mpsc::TryRecvError;
            let Some(worker) = &self.worker else { return };
            match worker.done.try_recv() {
                Ok(made) => {
                    // One that was stopped says nothing about the picture, should it be looked at again.
                    if let Some((want, cancel)) = self.busy.take()
                        && cancel.check().is_ok()
                    {
                        self.take(ctx, want, made);
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.worker = None;
                    self.restarts = self.restarts.saturating_add(1);
                    if let Some((want, _)) = self.busy.take() {
                        self.take(ctx, want, Err(BROKEN));
                    }
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = ctx;
    }

    /// How large `picture` is: what it was found to be, or else `told`, or else it is read from the
    /// picture. `None` until that is done; an error says why it can't be. A result of a model has no size
    /// recorded, and without one nothing can be placed, zoomed or compared.
    pub fn size(
        &mut self,
        ctx: &egui::Context,
        picture: Picture,
        told: Option<[u32; 2]>,
        read: impl Fn(Picture) -> Result<PreviewAssetRead, PreviewReadError>,
    ) -> Result<Option<[u32; 2]>, &'static str> {
        let known = match self.sizes.iter().position(|known| known.picture == picture) {
            // Asked for last, forgotten last.
            Some(at) => self.sizes.remove(at),
            None if told.is_some() => return Ok(told),
            None => Measured { picture, size: None, fault: None, used: true },
        };
        let (size, fault) = (known.size.or(told), known.fault);
        self.sizes.push(Measured { used: true, ..known });
        if size.is_some() {
            return Ok(size);
        }
        let now = ctx.input(|i| i.time);
        if self.busy.is_none() && fault.is_none_or(|(_, due)| now >= due) {
            self.start(ctx, Want::Size(picture), read);
        }
        let Some(known) = self.sizes.last() else { return Ok(None) };
        if let Some((why, due)) = known.fault {
            ask_again(ctx, now, due);
            return Err(why);
        }
        Ok(known.size)
    }

    /// What there is of `look`, of which `sight` is on the screen, in pixels of its frame, and `density`
    /// screen pixels show one of them. Asks for what is missing.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        look: Look,
        sight: Rect,
        density: f32,
        read: impl Fn(Picture) -> Result<PreviewAssetRead, PreviewReadError>,
    ) -> Shown {
        // Not from inside a closure that holds the context: it is asked here, once.
        let (limit, now) = ctx.input(|i| (u32::try_from(i.max_texture_side).unwrap_or(WHOLE_EDGE).max(1), i.time));
        let look = Look { frame: look.frame.map(|side| side.clamp(1, MAX_SIDE)), ..look };
        let at = match self.looks.iter().position(|seen| seen.look == look) {
            Some(at) => at,
            None => {
                // The one that was here before makes room: there is never a third.
                if self.looks.len() >= MAX_LOOKS {
                    match self.looks.iter().position(|seen| !seen.used) {
                        Some(old) => drop(self.looks.swap_remove(old)),
                        None => return Shown { whole: Ok(None), part: None, most: None },
                    }
                }
                self.looks.push(Seen { look, whole: None, part: None, fault: None, used: true });
                self.looks.len().saturating_sub(1)
            }
        };
        let whole = whole(look, limit);
        let wanted = part(look.frame, whole, sight, density, limit);
        let Some(seen) = self.looks.get_mut(at) else { return Shown { whole: Ok(None), part: None, most: None } };
        seen.used = true;
        if wanted.is_none() {
            seen.part = None;
        }
        let next = match (&seen.whole, wanted, &seen.part) {
            (None, ..) => Some(whole),
            (Some(_), Some(wanted), Some(there)) if serves(there.part, wanted, sight) => None,
            (Some(_), wanted, _) => wanted,
        };
        let waits = seen.fault.is_some_and(|(_, at)| now < at);
        if let Some(next) = next.filter(|_| self.busy.is_none() && !waits) {
            self.start(ctx, Want::Piece(look, next), read);
        }
        let Some(seen) = self.looks.get(at) else { return Shown { whole: Ok(None), part: None, most: None } };
        if let Some((_, due)) = seen.fault {
            ask_again(ctx, now, due);
        }
        Shown {
            whole: match (&seen.whole, seen.fault) {
                (Some(whole), _) => Ok(Some(whole.handle.id())),
                (None, Some((why, _))) => Err(why),
                (None, None) => Ok(None),
            },
            part: seen.part.as_ref().map(|part| (part.handle.id(), part.part.rect())),
            most: seen.whole.as_ref().and_then(|whole| whole.most).max(seen.part.as_ref().and_then(|part| part.most)),
        }
    }

    /// Lets go of what wasn't asked for in this frame. Call it after [`Self::show`].
    pub fn end(&mut self) {
        self.looks.retain(|seen| seen.used);
        self.sizes.retain(|known| known.used || known.size.is_some());
        let over = self.sizes.len().saturating_sub(MAX_SIZES);
        self.sizes.drain(..over);
        if let Some((want, cancel)) = &self.busy
            && !match want {
                Want::Size(picture) => self.sizes.iter().any(|known| known.picture == *picture && known.used),
                Want::Piece(look, _) => self.looks.iter().any(|seen| seen.look == *look),
            }
        {
            cancel.cancel();
        }
    }

    /// Nothing is looked at any more.
    pub fn close(&mut self) {
        self.looks.clear();
        self.sizes.iter_mut().for_each(|known| known.used = false);
        self.end();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(worker) = &self.worker {
            worker.forget();
        }
        #[cfg(target_arch = "wasm32")]
        self.maker.forget();
    }

    fn start(&mut self, ctx: &egui::Context, want: Want, read: impl Fn(Picture) -> Result<PreviewAssetRead, PreviewReadError>) {
        let mut sources = Vec::with_capacity(MAX_LOOKS);
        let (first, second) = match want {
            Want::Size(picture) => (picture, None),
            Want::Piece(look, _) => (look.first, look.second.map(|(picture, _)| picture)),
        };
        for picture in std::iter::once(first).chain(second) {
            match read(picture) {
                Ok(source) if Picture::from(&source) == picture => sources.push(source),
                Ok(_) => return self.take(ctx, want, Err(BROKEN)),
                Err(why) => return self.take(ctx, want, Err(fault(why))),
            }
        }
        let cancel = TransferCancel::default();
        let job = Job { want, sources, cancel: cancel.clone() };
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.worker.is_none() && self.restarts <= MAX_RESTARTS {
                self.worker = worker::Worker::start(ctx.clone());
            }
            if self.worker.as_mut().is_some_and(|worker| worker.submit(job)) {
                self.busy = Some((want, cancel));
            } else {
                self.take(ctx, want, Err(BROKEN));
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let made = self.maker.make(&job);
            self.take(ctx, want, made);
            ctx.request_repaint();
        }
    }

    /// Puts a piece where it belongs, if anyone still looks at it.
    fn take(&mut self, ctx: &egui::Context, want: Want, made: Result<Made, Fault>) {
        let fault = made.as_ref().err().map(|Fault { why, again }| (*why, if *again { ctx.input(|i| i.time) + AGAIN_SECS } else { f64::INFINITY }));
        let (sizes, image, most) = made.map_or((Vec::new(), None, None), |made| (made.sizes, made.image, made.most));
        for (picture, size) in sizes {
            match self.sizes.iter_mut().find(|known| known.picture == picture) {
                Some(known) => (known.size, known.fault) = (Some(size), None),
                None => self.sizes.push(Measured { picture, size: Some(size), fault: None, used: false }),
            }
        }
        match want {
            Want::Size(picture) => {
                if let Some(known) = self.sizes.iter_mut().find(|known| known.picture == picture) {
                    known.fault = fault;
                }
            }
            Want::Piece(look, part) => {
                let Some(seen) = self.looks.iter_mut().find(|seen| seen.look == look) else { return };
                seen.fault = fault;
                if let Some(image) = image {
                    let handle = ctx.load_texture("viewer", image, TextureOptions::LINEAR);
                    let place = if part.whole { &mut seen.whole } else { &mut seen.part };
                    *place = Some(Texture { handle, part, most });
                }
            }
        }
    }

    /// Whether everything asked for has come.
    #[cfg(test)]
    pub(crate) fn settled(&self) -> bool {
        self.busy.is_none()
    }

    /// The bytes of all textures.
    #[cfg(test)]
    pub(crate) fn texture_bytes(&self) -> usize {
        let textures = self.looks.iter().flat_map(|seen| [&seen.whole, &seen.part]).flatten();
        textures.map(|texture| texture.part.out.iter().map(|side| *side as usize).product::<usize>() * 4).sum()
    }
}

/// Asks for the frame in which something is worth trying again.
fn ask_again(ctx: &egui::Context, now: f64, due: f64) {
    if due.is_finite() {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64((due - now).clamp(0.1, AGAIN_SECS)));
    }
}

/// All of a look, scaled down when it is larger than a texture may be.
fn whole(Look { frame, drawn, .. }: Look, limit: u32) -> Part {
    let edge = WHOLE_EDGE.min(limit);
    let (w, h) = if drawn {
        // As large as the texture may be: `fit_within` never makes anything larger itself.
        let up = (edge / frame[0].max(frame[1]).max(1)).saturating_add(1);
        fit_within(frame[0].saturating_mul(up), frame[1].saturating_mul(up), edge)
    } else {
        fit_within(frame[0], frame[1], edge)
    };
    Part { from: [0, 0], size: frame, out: [w.max(1), h.max(1)], whole: true }
}

/// The part to have for `sight`, when `whole` is too coarse for it.
fn part(frame: [u32; 2], whole: Part, sight: Rect, density: f32, limit: u32) -> Option<Part> {
    // A picture has no more to show than its own pixels.
    let needed = if density.is_finite() { density.clamp(0.0, 1.0) } else { 1.0 };
    let all = Rect::from_min_size(Pos2::ZERO, Vec2::new(frame[0] as f32, frame[1] as f32));
    let sight = sight.intersect(all);
    if needed <= whole.density() * 1.01 || !sight.is_positive() {
        return None;
    }
    // One of its pixels for 1, 2, 4… of the frame's, so that a little more zoom doesn't ask for another.
    let mut step = 1u32;
    while step < 1 << 12 && 1.0 / (step as f32 * 2.0) >= needed {
        step = step.saturating_mul(2);
    }
    let edge = PART_EDGE.min(limit);
    // With room round it to pan into; then with less and without; then coarser, until it fits.
    for (step, room) in [(step, 0.35), (step, 0.15), (step, 0.0)].into_iter().chain((1..12).map(|more| (step.saturating_mul(1 << more), 0.0))) {
        let grid = GRID.saturating_mul(step);
        let around = sight.expand2(sight.size() * room).intersect(all);
        let side = |from: f32, to: f32, length: u32| {
            let from = (from.max(0.0) as u32 / grid).saturating_mul(grid).min(length.saturating_sub(1));
            let to = (to.max(0.0).ceil() as u32).div_ceil(grid).saturating_mul(grid).clamp(from.saturating_add(1), length);
            (from, to.saturating_sub(from))
        };
        let (x, w) = side(around.left(), around.right(), frame[0]);
        let (y, h) = side(around.top(), around.bottom(), frame[1]);
        let out = [w.div_ceil(step), h.div_ceil(step)];
        if out.iter().all(|side| *side <= edge) && u64::from(out[0]).saturating_mul(u64::from(out[1])) <= PART_PIXELS {
            let part = Part { from: [x, y], size: [w, h], out, whole: false };
            return (part.density() > whole.density() * 1.01).then_some(part);
        }
    }
    None
}

/// Whether the part `there` will do instead of `wanted`: it has all that is in sight, as sharp.
fn serves(there: Part, wanted: Part, sight: Rect) -> bool {
    let all = there.rect();
    let inside = sight.intersect(Rect::from_min_max(Pos2::ZERO, wanted.rect().max.max(all.max)));
    there.density() >= wanted.density() * 0.99 && all.expand(1.5).contains_rect(inside)
}

/// Makes the pieces, and keeps what it decoded for them.
#[derive(Default)]
struct Maker {
    kept: Vec<(Picture, Arc<Decoded>)>,
}

/// All pixels of a picture, upright, and its own size: of a drawing that isn't theirs.
struct Decoded {
    pixels: Thumbnail,
    size: [u32; 2],
}

impl Maker {
    fn forget(&mut self) {
        self.kept.clear();
    }

    fn make(&mut self, job: &Job) -> Result<Made, Fault> {
        // A panic in a decoder is one picture that can't be shown.
        let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.piece(job)));
        made.unwrap_or_else(|_| {
            self.forget();
            Err(BROKEN)
        })
    }

    fn piece(&mut self, job: &Job) -> Result<Made, Fault> {
        let stop = || job.cancel.check().is_err();
        let (mut sizes, mut sampled) = (Vec::with_capacity(MAX_LOOKS), Vec::with_capacity(MAX_LOOKS));
        for source in &job.sources {
            let picture = self.pixels(source, &job.cancel)?;
            sizes.push((source.into(), picture.size));
            if let Want::Piece(look, part) = job.want {
                sampled.push(sample(&picture.pixels, look.frame, part, &stop).ok_or(fault(PreviewReadError::Cancelled))?);
            }
        }
        let Want::Piece(look, part) = job.want else { return Ok(Made { sizes, image: None, most: None }) };
        let size = part.out.map(|side| side as usize);
        let mut sampled = sampled.into_iter();
        let (Some(first), second) = (sampled.next(), sampled.next()) else { return Err(BROKEN) };
        let Some((second, (_, gain))) = second.zip(look.second) else {
            return Ok(Made { sizes, image: Some(ColorImage::new(size, first.pixels)), most: None });
        };
        let (image, most) = difference(first, &second, gain);
        Ok(Made { sizes, image: Some(ColorImage::new(size, image)), most: Some(most) })
    }

    fn pixels(&mut self, source: &PreviewAssetRead, cancel: &TransferCancel) -> Result<Arc<Decoded>, Fault> {
        let picture = Picture::from(source);
        if let Some(at) = self.kept.iter().position(|(kept, _)| *kept == picture) {
            // Used last, dropped last.
            let kept = self.kept.remove(at);
            let pixels = Arc::clone(&kept.1);
            self.kept.push(kept);
            return Ok(pixels);
        }
        let pixels = Arc::new(decode(source, cancel)?);
        let size = pixels.pixels.byte_size();
        if size <= KEEP_BYTES {
            while !self.kept.is_empty() && self.kept.iter().map(|(_, kept)| kept.pixels.byte_size()).sum::<usize>().saturating_add(size) > KEEP_BYTES {
                self.kept.remove(0);
            }
            self.kept.push((picture, Arc::clone(&pixels)));
        }
        Ok(pixels)
    }
}

/// What a browser can't work on while the page waits: a picture of `len` bytes that is `drawing` from
/// shapes, or has `size` pixels.
#[cfg(any(test, target_arch = "wasm32"))]
fn refused(len: u64, drawing: bool, size: impl FnOnce() -> Result<[u32; 2], Fault>) -> Result<(), Fault> {
    if drawing {
        return Err(Fault { why: "An SVG drawing can't be shown large in the browser. The desktop app can show it.", again: false });
    }
    if len > INLINE_BYTES {
        return Err(fault(PreviewReadError::TooLarge));
    }
    let [w, h] = size()?.map(u64::from);
    if w.saturating_mul(h).saturating_mul(4) > crate::preview::MAX_INLINE_PIXEL_BYTES { Err(fault(PreviewReadError::TooLarge)) } else { Ok(()) }
}

/// All pixels of a picture, upright.
fn decode(source: &PreviewAssetRead, cancel: &TransferCancel) -> Result<Decoded, Fault> {
    let limits = Limits::default();
    #[cfg(target_arch = "wasm32")]
    {
        let Some(bytes) = source.resident() else { return Err(fault(PreviewReadError::Unavailable)) };
        refused(source.byte_len(), nodecraft_media::svg::recognizes(bytes), || {
            nodecraft_media::probe_image(bytes, &limits).map(|size| [size.width, size.height]).map_err(|_| BROKEN)
        })?;
    }
    let bytes = source.read_verified(cancel, &Default::default()).map_err(fault)?;
    source.validate_image(&bytes).map_err(fault)?;
    if nodecraft_media::svg::recognizes(&bytes) {
        let raster = nodecraft_media::svg::render(&bytes, WHOLE_EDGE, &limits).map_err(|_| BROKEN)?;
        let size = [raster.source_width, raster.source_height];
        return Ok(Decoded { pixels: Thumbnail::new(raster.width, raster.height, raster.rgba).map_err(|_| BROKEN)?, size });
    }
    // In the colours the small copy and everything that works on it have.
    let decoded = if source.converts_colors() { decode_image_in_srgb(&bytes, &limits) } else { decode_image(&bytes, &limits) };
    let (_, image) = decoded.map_err(|_| BROKEN)?;
    drop(bytes);
    let pixels = nodecraft_media::pixels(image);
    Ok(Decoded { size: [pixels.width(), pixels.height()], pixels })
}

/// Where one pixel of a piece takes its colour from, along one side of a picture.
#[derive(Clone, Copy)]
struct Tap {
    from: usize,
    /// The one after the last, when several are averaged; the second of two otherwise.
    to: usize,
    /// How much of the second one.
    blend: f32,
}

/// The taps of `out` pixels that show `length` of a frame from `from` on, on which `pixels` of a picture
/// stand from `left`, `wide` wide. `None` beside it. Also whether they are averages.
fn taps(from: u32, length: u32, out: u32, left: f32, wide: f32, pixels: u32) -> (Vec<Option<Tap>>, bool) {
    let scale = f64::from(pixels) / f64::from(wide.max(f32::MIN_POSITIVE));
    let step = f64::from(length) / f64::from(out.max(1)) * scale;
    let start = (f64::from(from) - f64::from(left)) * scale;
    let average = step > 1.001;
    let last = pixels.saturating_sub(1);
    let taps = (0..out).map(|n| {
        let (a, b) = (start + f64::from(n) * step, start + f64::from(n.saturating_add(1)) * step);
        let middle = (a + b) / 2.0;
        if !(0.0..f64::from(pixels)).contains(&middle) {
            return None;
        }
        if average {
            let from = ((a + 0.001).max(0.0) as u32).min(last);
            let to = ((b - 0.001).ceil().max(0.0) as u32).clamp(from.saturating_add(1), pixels);
            return Some(Tap { from: from as usize, to: to as usize, blend: 0.0 });
        }
        let at = (middle - 0.5).max(0.0);
        let from = (at as u32).min(last);
        let blend = (at - f64::from(from)) as f32;
        let blend = if blend < 0.004 { 0.0 } else { blend.min(1.0) };
        Some(Tap { from: from as usize, to: from.saturating_add(1).min(last) as usize, blend })
    });
    (taps.collect(), average)
}

/// What a picture shows in a part of the frame it is fitted into.
struct Sampled {
    pixels: Vec<Color32>,
    /// The columns and rows it covers.
    covers: [Vec<bool>; 2],
}

fn sample(picture: &Thumbnail, frame: [u32; 2], part: Part, stop: &impl Fn() -> bool) -> Option<Sampled> {
    let place = placed([picture.width(), picture.height()], frame);
    let (columns, average) = taps(part.from[0], part.size[0], part.out[0], place.left(), place.width(), picture.width());
    let (rows, _) = taps(part.from[1], part.size[1], part.out[1], place.top(), place.height(), picture.height());
    let (rgba, width) = (picture.rgba(), picture.width() as usize);
    let pixel = |x: usize, y: usize| {
        let at = y.saturating_mul(width).saturating_add(x).saturating_mul(4);
        match rgba.get(at..at.saturating_add(4)) {
            Some([r, g, b, a]) => Color32::from_rgba_unmultiplied(*r, *g, *b, *a),
            _ => Color32::TRANSPARENT,
        }
    };
    let mut pixels = Vec::with_capacity(columns.len().saturating_mul(rows.len()));
    for row in &rows {
        if stop() {
            return None;
        }
        for column in &columns {
            let (Some(x), Some(y)) = (column, row) else {
                pixels.push(Color32::TRANSPARENT);
                continue;
            };
            pixels.push(if average {
                let (mut sum, mut count) = ([0u64; 4], 0u64);
                for y in y.from..y.to.max(y.from.saturating_add(1)) {
                    for x in x.from..x.to {
                        let color = pixel(x, y).to_array();
                        for (sum, part) in sum.iter_mut().zip(color) {
                            *sum = sum.saturating_add(u64::from(part));
                        }
                        count = count.saturating_add(1);
                    }
                }
                let half = count / 2;
                let [r, g, b, a] = sum.map(|sum| u8::try_from(sum.saturating_add(half) / count.max(1)).unwrap_or(u8::MAX));
                Color32::from_rgba_premultiplied(r, g, b, a)
            } else {
                let across = |y: usize| if x.blend > 0.0 { mix(pixel(x.from, y), pixel(x.to, y), x.blend) } else { pixel(x.from, y) };
                if y.blend > 0.0 { mix(across(y.from), across(y.to), y.blend) } else { across(y.from) }
            });
        }
    }
    let covers = [columns, rows].map(|taps| taps.iter().map(Option::is_some).collect());
    Some(Sampled { pixels, covers })
}

fn mix(a: Color32, b: Color32, blend: f32) -> Color32 {
    let (a, b) = (a.to_array(), b.to_array());
    let part = |n: usize| {
        let [a, b] = [&a, &b].map(|color| f32::from(color.get(n).copied().unwrap_or(0)));
        (a + (b - a) * blend).round() as u8
    };
    Color32::from_rgba_premultiplied(part(0), part(1), part(2), part(3))
}

/// How much two pictures differ in each colour, `gain` times as bright, and the largest difference.
/// Clear where only one of them is. What one can see through counts as much as a colour.
fn difference(first: Sampled, second: &Sampled, gain: u8) -> (Vec<Color32>, u8) {
    let Sampled { mut pixels, covers: [columns, rows] } = first;
    let [across, down] = &second.covers;
    let both = |one: &[bool], other: &[bool]| one.iter().zip(other).map(|(one, other)| *one && *other).collect::<Vec<_>>();
    let (columns, rows) = (both(&columns, across), both(&rows, down));
    let mut most = 0u8;
    let places = rows.iter().flat_map(|row| columns.iter().map(move |column| *row && *column));
    for ((one, other), covered) in pixels.iter_mut().zip(&second.pixels).zip(places) {
        if !covered {
            *one = Color32::TRANSPARENT;
            continue;
        }
        let clear = one.a().abs_diff(other.a());
        let [r, g, b] = [(one.r(), other.r()), (one.g(), other.g()), (one.b(), other.b())].map(|(one, other)| one.abs_diff(other).max(clear));
        most = most.max(r).max(g).max(b);
        *one = Color32::from_rgb(r.saturating_mul(gain), g.saturating_mul(gain), b.saturating_mul(gain));
    }
    (pixels, most)
}

#[cfg(not(target_arch = "wasm32"))]
mod worker {
    use super::{Fault, Job, Made, Maker};
    use std::sync::mpsc::{Receiver, Sender, channel};

    enum Task {
        Make(Box<Job>),
        Forget,
    }

    /// The one thread. It is given one piece at a time.
    pub(super) struct Worker {
        tasks: Option<Sender<Task>>,
        pub(super) done: Receiver<Result<Made, Fault>>,
        handle: Option<std::thread::JoinHandle<()>>,
        /// Stops the piece being made when the app closes.
        cancel: super::TransferCancel,
    }

    impl Worker {
        pub(super) fn start(ctx: egui::Context) -> Option<Self> {
            let (tasks, queue) = channel::<Task>();
            let (send, done) = channel();
            let work = move || {
                let mut maker = Maker::default();
                for task in queue {
                    match task {
                        Task::Forget => maker.forget(),
                        Task::Make(job) => {
                            let made = maker.make(&job);
                            // The files it read are let go of before anyone hears that it is done.
                            drop(job);
                            if send.send(made).is_err() {
                                break;
                            }
                            crate::wake::wake(&ctx);
                        }
                    }
                }
            };
            let handle = std::thread::Builder::new().name("nodecraft-viewer".into()).spawn(work).ok()?;
            Some(Self { tasks: Some(tasks), done, handle: Some(handle), cancel: Default::default() })
        }

        pub(super) fn submit(&mut self, job: Job) -> bool {
            self.cancel = job.cancel.clone();
            self.tasks.as_ref().is_some_and(|tasks| tasks.send(Task::Make(Box::new(job))).is_ok())
        }

        pub(super) fn forget(&self) {
            // A thread that is gone has forgotten it.
            let _ = self.tasks.as_ref().map(|tasks| tasks.send(Task::Forget));
        }
    }

    impl Drop for Worker {
        fn drop(&mut self) {
            self.cancel.cancel();
            self.tasks = None;
            if let Some(handle) = self.handle.take() {
                // It waits for one picture at most; a thread that panicked is over already.
                let _ = handle.join();
            }
        }
    }
}

#[cfg(test)]
#[path = "loupe_tests.rs"]
mod tests;
