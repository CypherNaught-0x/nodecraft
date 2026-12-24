//! Encoding finished pixels.
use super::Limits;
use crate::MediaError;
use image::codecs::{jpeg::JpegEncoder, png::PngEncoder};
use image::{ExtendedColorType, ImageBuffer, ImageEncoder as _, Rgba};
use std::io::{self, Write};

/// The qualities a photo that is too large as a PNG is tried at, the best first.
const JPEG_QUALITIES: [u8; 4] = [95, 90, 85, 80];

/// An encoded image and its MIME type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Encoded {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

/// Collects at most `max` bytes, then fails, so an encoder stops where its result can't be used.
struct Capped {
    out: Vec<u8>,
    max: usize,
    full: bool,
}
impl Write for Capped {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.out.len().saturating_add(bytes.len()) > self.max {
            self.full = true;
            return Err(io::Error::other("the image is larger than it may be"));
        }
        self.out.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn check(width: u32, height: u32, rgba: &[u8], limits: &Limits) -> Result<(), MediaError> {
    if width == 0 || height == 0 || width > limits.max_width || height > limits.max_height {
        return Err(MediaError::LimitExceeded(format!("{width}×{height} is outside {}×{}", limits.max_width, limits.max_height)));
    }
    let expected = u64::from(width).checked_mul(u64::from(height)).and_then(|n| n.checked_mul(4));
    if expected != Some(rgba.len() as u64) {
        return Err(MediaError::InvalidParameter("the pixel buffer doesn't match the image size"));
    }
    Ok(())
}

/// The PNG of checked pixels, or `None` once it is larger than `max` bytes.
fn png(width: u32, height: u32, rgba: &[u8], max: usize) -> Result<Option<Vec<u8>>, MediaError> {
    let mut out = Capped { out: Vec::new(), max, full: false };
    match PngEncoder::new(&mut out).write_image(rgba, width, height, ExtendedColorType::Rgba8) {
        Ok(()) if !out.full => Ok(Some(out.out)),
        _ if out.full => Ok(None),
        Err(e) => Err(MediaError::Decode(format!("can't encode PNG: {e}"))),
        Ok(()) => Ok(None),
    }
}

/// Encodes 8-bit RGBA pixels (`width × height × 4` bytes, row-major) as PNG. The pixel buffer
/// must match the size exactly, and the image is held to `limits`' width and height.
pub fn encode_png(width: u32, height: u32, rgba: &[u8], limits: &Limits) -> Result<Vec<u8>, MediaError> {
    check(width, height, rgba, limits)?;
    png(width, height, rgba, usize::MAX)?.ok_or_else(|| MediaError::LimitExceeded("the PNG is too large".into()))
}

/// Encodes 8-bit RGBA pixels as PNG, like [`encode_png`], when that takes at most `max` bytes. An
/// image without transparency that doesn't fit, as most large photos don't, becomes a JPEG at the
/// best quality of 80 to 95 that does. `None` when neither fits. An encoder is stopped as soon as
/// it is past `max`, so it never holds more than that.
pub fn encode_within(width: u32, height: u32, rgba: &[u8], limits: &Limits, max: usize) -> Result<Option<Encoded>, MediaError> {
    check(width, height, rgba, limits)?;
    if let Some(bytes) = png(width, height, rgba, max)? {
        return Ok(Some(Encoded { mime: "image/png", bytes }));
    }
    if rgba.as_chunks::<4>().0.iter().any(|[.., alpha]| *alpha != 255) {
        return Ok(None);
    }
    let view =
        ImageBuffer::<Rgba<u8>, &[u8]>::from_raw(width, height, rgba).ok_or(MediaError::InvalidParameter("the pixel buffer doesn't match the image size"))?;
    for quality in JPEG_QUALITIES {
        let mut out = Capped { out: Vec::new(), max, full: false };
        match JpegEncoder::new_with_quality(&mut out, quality).encode_image(&view) {
            _ if out.full => {}
            Ok(()) => return Ok(Some(Encoded { mime: "image/jpeg", bytes: out.out })),
            Err(e) => return Err(MediaError::Decode(format!("can't encode JPEG: {e}"))),
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageFormat, RgbaImage};

    /// Pixels no encoder makes much smaller.
    fn noise(width: u32, height: u32, alpha: u8) -> Vec<u8> {
        let mut state = 0x9e37_79b9_u32;
        (0..width * height)
            .flat_map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                let [r, g, b, _] = state.to_le_bytes();
                [r, g, b, alpha]
            })
            .collect()
    }

    #[test]
    fn a_result_that_fits_is_the_png_it_always_was() {
        let rgba = noise(40, 30, 200);
        let mut old = io::Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(RgbaImage::from_raw(40, 30, rgba.clone()).unwrap()).write_to(&mut old, ImageFormat::Png).unwrap();
        let png = encode_png(40, 30, &rgba, &Limits::default()).unwrap();
        assert_eq!(png, old.into_inner());
        assert_eq!(encode_within(40, 30, &rgba, &Limits::default(), png.len()).unwrap().unwrap(), Encoded { mime: "image/png", bytes: png });
    }

    #[test]
    fn a_photo_too_large_for_a_png_becomes_the_best_jpeg_that_fits() {
        let limits = Limits::default();
        let rgba = noise(256, 256, 255);
        let png = encode_png(256, 256, &rgba, &limits).unwrap().len();
        let first = encode_within(256, 256, &rgba, &limits, png - 1).unwrap().unwrap();
        assert_eq!(first.mime, "image/jpeg");
        let second = encode_within(256, 256, &rgba, &limits, first.bytes.len() - 1).unwrap().unwrap();
        assert!(second.bytes.len() < first.bytes.len());
        let (meta, picture) = crate::decode_image(&first.bytes, &limits).unwrap();
        assert_eq!((meta.width, meta.height, picture.width()), (256, 256, 256));
        // A picture with transparency isn't flattened behind anyone's back.
        assert_eq!(encode_within(256, 256, &noise(256, 256, 254), &limits, png - 4096).unwrap(), None);
        assert_eq!(encode_within(256, 256, &rgba, &limits, 100).unwrap(), None);
        assert!(encode_within(256, 256, rgba.get(..8).unwrap(), &limits, 100).is_err());
    }
}
