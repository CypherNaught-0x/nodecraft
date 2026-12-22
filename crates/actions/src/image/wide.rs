//! Wide Gaussians, computed on a reduced copy (reference version 2). An exact Gaussian costs more
//! the stronger it is; this one costs less. The image is averaged down by a whole factor, blurred
//! there with a small Gaussian and enlarged again. Both the averaging and the enlarging are
//! B-splines, whose spread is the same wherever a pixel falls in its block, so the small Gaussian
//! makes up exactly the rest and the three together spread light as the asked-for sigma does.
use super::color::Pixel;
use super::geometry::pixel;
use super::raster::buffer;
use super::validate::{add, mul};
use super::{CpuExecutor, ImageError as E, ImageLimits, Raster};

/// The strongest Gaussian computed exactly, tap by tap; one above it takes the reduced copy.
pub const EXACT_SIGMA: f64 = 4.;
/// Blocks kept around the reduced copy on every side: far enough out that the outermost ones see
/// only the edge pixel, so clamping there is the same as clamping the full-size image.
pub const WIDE_MARGIN: u32 = 2;

/// How a wide Gaussian is computed: shared by the CPU reference and alternate executors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WideBlur {
    /// Source pixels per side of a reduced pixel, at least 2.
    pub factor: u32,
    /// The reduced copy's size, its margins included.
    pub width: u32,
    pub height: u32,
    /// The Gaussian applied to the reduced copy, in its own pixels.
    pub sigma: f64,
}

impl WideBlur {
    /// The plan for `sigma` on a `width`×`height` image; None when it is computed exactly.
    pub(super) fn new(width: u32, height: u32, sigma: f64) -> Option<Self> {
        if sigma <= EXACT_SIGMA || !sigma.is_finite() {
            return None;
        }
        // At least two reduced pixels of sigma: the detail the reduction folds back is blurred away.
        let factor = ((sigma / 2.) as u32).max(2);
        let k = f64::from(factor);
        // Variances add: (k²-1)/4 for the reduction, k²/4 for the enlargement.
        let rest = (sigma * sigma + 0.25) / (k * k) - 0.5;
        let side = |v: u32| v.div_ceil(factor).saturating_add(2 * WIDE_MARGIN);
        Some(Self { factor, width: side(width), height: side(height), sigma: rest.max(0.).sqrt() })
    }
    /// Taps either side of the reduced Gaussian's centre.
    pub fn radius(self) -> u32 {
        (self.sigma * 3.).ceil() as u32
    }
    /// The reduction's weights along one side, over the `3 * factor - 2` pixels around a block:
    /// a box of `factor` pixels convolved with itself twice.
    pub fn reduce_weights(self) -> Vec<f64> {
        let k = self.factor as usize;
        let mut weights = vec![1. / k as f64; k];
        for _ in 0..2 {
            let mut next = vec![0.; weights.len() + k - 1];
            for (i, weight) in weights.iter().enumerate() {
                for slot in next.iter_mut().skip(i).take(k) {
                    *slot += weight / k as f64;
                }
            }
            weights = next;
        }
        weights
    }
    /// The enlargement's three weights for each pixel of a block: the block before, its own, and
    /// the one after.
    fn enlarge_weights(self) -> Vec<[f64; 3]> {
        (0..self.factor)
            .map(|i| {
                let d = (f64::from(i) + 0.5) / f64::from(self.factor) - 0.5;
                [0.5 * (0.5 - d).powi(2), 0.75 - d * d, 0.5 * (0.5 + d).powi(2)]
            })
            .collect()
    }
    /// Work and scratch bytes for an image of `width`×`height`.
    pub(super) fn cost(self, width: u32, height: u32) -> Result<(u64, u64), E> {
        let (w, h) = (u64::from(width), u64::from(height));
        let (rw, rh) = (u64::from(self.width), u64::from(self.height));
        let reduce = 3 * u64::from(self.factor) - 2;
        let taps = 2 * u64::from(self.radius()) + 1;
        let cells = mul(rw, rh)?;
        // Every source row reduced along its length, then each reduced row gathered from `reduce`
        // of them; two passes of the small Gaussian; three blocks each way to enlarge.
        let down = add(mul(mul(h, rw)?, reduce)?, mul(cells, reduce)?)?;
        let blur = mul(cells, 2 * taps)?;
        let up = add(mul(mul(h, rw)?, 3)?, mul(mul(w, h)?, 4)?)?;
        // The reduced copy and six rows of it.
        Ok((add(add(down, blur)?, up)?, add(mul(add(cells, mul(rw, 6)?)?, 16)?, 4096)?))
    }
}

type Cell = [f32; 4];

fn cells(count: usize) -> Result<Vec<Cell>, E> {
    let mut out = Vec::new();
    out.try_reserve_exact(count).map_err(|_| E::Allocation)?;
    out.resize(count, [0.; 4]);
    Ok(out)
}

/// The normalized Gaussian of `sigma` over `2 * radius + 1` taps.
fn gaussian(sigma: f64, radius: u32) -> Vec<f64> {
    let mut weights: Vec<f64> = (0..=2 * radius)
        .map(|i| {
            let d = f64::from(i) - f64::from(radius);
            if d == 0. { 1. } else { (-0.5 * (d / sigma).powi(2)).exp() }
        })
        .collect();
    let total: f64 = weights.iter().sum();
    for weight in &mut weights {
        *weight /= total;
    }
    weights
}

fn at(row: &[Cell], x: i64) -> Pixel {
    let last = i64::try_from(row.len()).unwrap_or(1).saturating_sub(1).max(0);
    row.get(x.clamp(0, last) as usize).copied().map(Pixel::load).unwrap_or_default()
}

/// `src` blurred by `plan`, each pixel passed through `finish` with its place and blurred light.
pub(super) fn apply(
    src: &Raster,
    plan: WideBlur,
    exec: &CpuExecutor,
    l: ImageLimits,
    finish: impl Fn(u32, u32, Pixel) -> Pixel + Sync + Send,
) -> Result<Raster, E> {
    let (width, height) = (src.width() as usize, src.height() as usize);
    let (rw, rh) = (plan.width as usize, plan.height as usize);
    let (k, margin) = (i64::from(plan.factor), i64::from(WIDE_MARGIN));
    let mut out = buffer(l.image_bytes(src.width(), src.height())? as usize)?;
    let reduce = plan.reduce_weights();
    let blur = gaussian(plan.sigma, plan.radius());
    let radius = i64::from(plan.radius());

    // Down. Reduced cell `j` gathers `reduce.len()` pixels from `(j - margin) * k - (k - 1)`; rows
    // past the image repeat its edge row, which is reduced along its length only once.
    let mut small = cells(rw.checked_mul(rh).ok_or(E::ScratchLimit)?)?;
    let mut line = cells(rw)?;
    let mut held = None;
    let span = reduce.len() as i64;
    let first = -margin * k - (k - 1);
    for vy in first..(rh as i64 - 1 - margin) * k - (k - 1) + span {
        exec.check_cancelled()?;
        let sy = vy.clamp(0, height as i64 - 1) as u32;
        if held != Some(sy) {
            held = Some(sy);
            for (j, cell) in line.iter_mut().enumerate() {
                if j % 64 == 0 {
                    exec.check_cancelled()?;
                }
                let start = (j as i64 - margin) * k - (k - 1);
                let mut sum = Pixel::default();
                for (x, weight) in (start..).zip(&reduce) {
                    sum = sum.plus(pixel(src, x.clamp(0, width as i64 - 1) as u32, sy).scale(*weight));
                }
                *cell = sum.stored();
            }
        }
        // The up to three reduced rows this source row falls in.
        let lowest = (vy + k - 1 - (span - 1)).div_euclid(k) + margin;
        for j in lowest.max(0)..=(vy + k - 1).div_euclid(k) + margin {
            let offset = vy - ((j - margin) * k - (k - 1));
            let Some(weight) = usize::try_from(offset).ok().and_then(|i| reduce.get(i)) else { continue };
            let Some(row) = usize::try_from(j).ok().filter(|j| *j < rh).and_then(|j| small.get_mut(j * rw..(j + 1) * rw)) else { continue };
            for (cell, part) in row.iter_mut().zip(&line) {
                *cell = Pixel::load(*cell).plus(Pixel::load(*part).scale(*weight)).stored();
            }
        }
    }

    // The small Gaussian along each row, in place.
    for row in small.chunks_exact_mut(rw) {
        exec.check_cancelled()?;
        line.copy_from_slice(row);
        for (x, cell) in row.iter_mut().enumerate() {
            let mut sum = Pixel::default();
            for (i, weight) in (-radius..).zip(&blur) {
                sum = sum.plus(at(&line, x as i64 + i).scale(*weight));
            }
            *cell = sum.stored();
        }
    }

    // Down the columns a row at a time, as the enlargement reaches it: it needs three at once.
    let mut ring = cells(rw * 3)?;
    let mut loaded = 0usize;
    let phases = plan.enlarge_weights();
    for y in 0..height {
        exec.check_cancelled()?;
        let block = y / plan.factor as usize + margin as usize;
        while loaded <= block + 1 {
            exec.check_cancelled()?;
            let slot = loaded % 3;
            let Some(row) = ring.get_mut(slot * rw..(slot + 1) * rw) else { return Err(E::BufferShape) };
            for (x, cell) in row.iter_mut().enumerate() {
                let mut sum = Pixel::default();
                for (i, weight) in (-radius..).zip(&blur) {
                    let from = (loaded as i64 + i).clamp(0, rh as i64 - 1) as usize;
                    if let Some(px) = small.get(from * rw + x) {
                        sum = sum.plus(Pixel::load(*px).scale(*weight));
                    }
                }
                *cell = sum.stored();
            }
            loaded += 1;
        }
        let Some(weights) = phases.get(y % plan.factor as usize) else { return Err(E::BufferShape) };
        for (x, cell) in line.iter_mut().enumerate() {
            let mut sum = Pixel::default();
            for (row, weight) in (block - 1..).zip(weights) {
                if let Some(px) = ring.get((row % 3) * rw + x) {
                    sum = sum.plus(Pixel::load(*px).scale(*weight));
                }
            }
            *cell = sum.stored();
        }
        let Some(dst) = out.get_mut(y * width * 4..(y + 1) * width * 4) else { return Err(E::BufferShape) };
        exec.pixels(dst, src.width(), |x, _| {
            let block = i64::from(x / plan.factor) + margin;
            let mut sum = Pixel::default();
            for (cell, weight) in (block - 1..).zip(phases.get((x % plan.factor) as usize).into_iter().flatten()) {
                sum = sum.plus(at(&line, cell).scale(*weight));
            }
            finish(x, y as u32, sum).straight().bytes()
        })?;
    }
    Raster::output(src.width(), src.height(), out, l)
}
