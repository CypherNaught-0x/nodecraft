//! Image metadata and decoding behind size caps.

mod color;
mod profile;
mod reader;
pub use profile::RgbProfile;
/// A one-colour PNG with an embedded Display P3 profile, for other crates' tests.
#[cfg(any(test, feature = "fixtures"))]
pub use profile::display_p3_png;
pub use reader::{MAX_IMAGE_PROBE_BYTES, probe_image_reader};

use std::io::Cursor;

use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};

use crate::{MediaError, MediaKind, sniff};

/// Caps on what [`probe_image`] and [`decode_image`] accept. The defaults suit pasted and
/// generated images; lower them for untrusted bulk imports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Largest encoded input, in bytes.
    pub max_input_bytes: u64,
    /// Widest image, in pixels.
    pub max_width: u32,
    /// Tallest image, in pixels.
    pub max_height: u32,
    /// Most memory the decoder may allocate at once, decoded pixels included.
    pub max_alloc: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self { max_input_bytes: 256 * 1024 * 1024, max_width: 16_384, max_height: 16_384, max_alloc: 1024 * 1024 * 1024 }
    }
}

impl Limits {
    fn for_decoder(&self) -> image::Limits {
        let mut l = image::Limits::default();
        l.max_image_width = Some(self.max_width);
        l.max_image_height = Some(self.max_height);
        l.max_alloc = Some(self.max_alloc);
        l
    }
}

/// Encodes 8-bit RGBA pixels (`width × height × 4` bytes, row-major) as PNG. The pixel buffer
/// must match the size exactly, and the image is held to `limits`' width and height.
pub fn encode_png(width: u32, height: u32, rgba: &[u8], limits: &Limits) -> Result<Vec<u8>, MediaError> {
    if width == 0 || height == 0 || width > limits.max_width || height > limits.max_height {
        return Err(MediaError::LimitExceeded(format!("{width}×{height} is outside {}×{}", limits.max_width, limits.max_height)));
    }
    let expected = u64::from(width).checked_mul(u64::from(height)).and_then(|n| n.checked_mul(4));
    if expected != Some(rgba.len() as u64) {
        return Err(MediaError::InvalidParameter("the pixel buffer doesn't match the image size"));
    }
    let buffer =
        image::RgbaImage::from_raw(width, height, rgba.to_vec()).ok_or(MediaError::InvalidParameter("the pixel buffer doesn't match the image size"))?;
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(buffer).write_to(&mut out, ImageFormat::Png).map_err(|e| MediaError::Decode(format!("can't encode PNG: {e}")))?;
    Ok(out.into_inner())
}

/// The channel layout of an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColorModel {
    Gray,
    GrayAlpha,
    Rgb,
    Rgba,
}

/// What an image is, read from its header without decoding the pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImageMeta {
    pub mime: &'static str,
    /// Width as displayed, after the file's EXIF orientation is applied.
    pub width: u32,
    /// Height as displayed, after the file's EXIF orientation is applied.
    pub height: u32,
    /// The colour layout stored in the file.
    pub color: ColorModel,
    /// Bits per channel stored in the file (1, 2, 4, 8, 16 or 32).
    pub bits_per_channel: u8,
    pub has_alpha: bool,
    /// What the file says about its colour space, or `None` where this build doesn't read
    /// everything the format can say (#393). [`image_profile`] reads the profile itself.
    pub color_tag: Option<ColorTag>,
}

/// What an image file says about its colour space, from the signals this build reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColorTag {
    /// The file declares no colour space.
    Untagged,
    /// The file declares sRGB (a PNG `sRGB` chunk).
    Srgb,
    /// The file embeds an ICC profile, or profile data that can't be read.
    IccProfile,
    /// The file declares a colour space another way: a PNG `cICP`, `gAMA` or `cHRM` chunk.
    Other,
}

/// Reads an image's format, size and colour layout from its header, without decoding the pixels.
///
/// Fails with [`MediaError::LimitExceeded`] for an image [`decode_image`] would refuse.
pub fn probe_image(bytes: &[u8], limits: &Limits) -> Result<ImageMeta, MediaError> {
    let (meta, _, _) = open(bytes, limits)?;
    Ok(meta)
}

/// Whether displaying an image requires an EXIF rotation or reflection. Reads bounded headers
/// without decoding pixels, so hosts forwarding the original bytes can refuse ambiguous geometry.
pub fn image_requires_orientation(bytes: &[u8], limits: &Limits) -> Result<bool, MediaError> {
    let (_, orientation, _) = open(bytes, limits)?;
    Ok(orientation != Orientation::NoTransforms)
}

/// The embedded RGB profile [`decode_image_in_srgb`] converts an image from, read from its header;
/// `None` for an image without one, or with one this build doesn't apply.
pub fn image_profile(bytes: &[u8], limits: &Limits) -> Option<RgbProfile> {
    let (meta, _, mut decoder) = open(bytes, limits).ok()?;
    embedded(bytes, &meta, &mut decoder).map(|profile| profile.name)
}

/// The profile of an opened colour image. Another colour space the file declares (a PNG `cICP`
/// chunk) outranks it, and a WebP whose chunks reach past its end isn't asked: its decoder would
/// allocate what they claim.
fn embedded(bytes: &[u8], meta: &ImageMeta, decoder: &mut impl ImageDecoder) -> Option<profile::Source> {
    if !matches!(meta.color, ColorModel::Rgb | ColorModel::Rgba)
        || matches!(meta.color_tag, Some(tag) if tag != ColorTag::IccProfile)
        || (meta.mime == "image/webp" && !color::webp_exif_fits(bytes))
    {
        return None;
    }
    let icc = decoder.icc_profile().ok().flatten()?;
    profile::Source::read(&icc)
}

/// As [`decode_image`], with the colours converted to sRGB from the image's embedded RGB profile.
/// An image without one, or with one this build doesn't apply, decodes as [`decode_image`] does.
pub fn decode_image_in_srgb(bytes: &[u8], limits: &Limits) -> Result<(ImageMeta, DynamicImage), MediaError> {
    let (meta, orientation, mut decoder) = open(bytes, limits)?;
    let profile = embedded(bytes, &meta, &mut decoder);
    let mut image = DynamicImage::from_decoder(decoder)?;
    if let Some(profile) = profile {
        profile.convert(&mut image);
    }
    image.apply_orientation(orientation);
    Ok((meta, image))
}

/// Decodes an image (the first frame of an animation) within `limits`, upright: the file's EXIF
/// orientation is applied. Its colours are the stored ones, whatever profile the file embeds.
pub fn decode_image(bytes: &[u8], limits: &Limits) -> Result<(ImageMeta, DynamicImage), MediaError> {
    let (meta, orientation, decoder) = open(bytes, limits)?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok((meta, image))
}

/// Sniffs, checks the caps and reads the header. The decoders only check width and height
/// themselves (and most ignore `max_alloc`), so the decoded size, plus the copy a rotation makes,
/// is reserved against `max_alloc` here before any pixels are allocated.
fn open<'a>(bytes: &'a [u8], limits: &Limits) -> Result<(ImageMeta, Orientation, impl ImageDecoder + 'a), MediaError> {
    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if size > limits.max_input_bytes {
        return Err(MediaError::TooLarge { size, limit: limits.max_input_bytes });
    }
    let sniffed = sniff(bytes).ok_or(MediaError::Unrecognized)?;
    let format = decodable_format(sniffed.mime).filter(|_| sniffed.kind == MediaKind::Image).ok_or(MediaError::Unsupported { mime: sniffed.mime })?;
    let mut reader = ImageReader::new(Cursor::new(bytes));
    reader.set_format(format);
    reader.limits(limits.for_decoder());
    let mut decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 {
        return Err(MediaError::Decode(format!("image has no pixels ({w}×{h})")));
    }
    // A damaged EXIF block is not worth refusing the image for; show it as stored.
    let orientation = if format == ImageFormat::WebP && !color::webp_exif_fits(bytes) {
        Orientation::NoTransforms
    } else {
        decoder.orientation().unwrap_or(Orientation::NoTransforms)
    };
    let mut budget = limits.for_decoder();
    budget.reserve(decoder.total_bytes())?;
    if orientation != Orientation::NoTransforms {
        budget.reserve(decoder.total_bytes())?;
    }
    let color_tag = color::color_tag(format, &mut Cursor::new(bytes));
    let mut meta = meta_of(sniffed.mime, &decoder, color_tag);
    if matches!(orientation, Orientation::Rotate90 | Orientation::Rotate270 | Orientation::Rotate90FlipH | Orientation::Rotate270FlipH) {
        std::mem::swap(&mut meta.width, &mut meta.height);
    }
    Ok((meta, orientation, decoder))
}

/// The formats this build decodes. The sniffed MIME type picks the decoder, never a file name.
fn decodable_format(mime: &str) -> Option<ImageFormat> {
    Some(match mime {
        "image/png" => ImageFormat::Png,
        "image/jpeg" => ImageFormat::Jpeg,
        "image/gif" => ImageFormat::Gif,
        "image/webp" => ImageFormat::WebP,
        "image/bmp" => ImageFormat::Bmp,
        "image/tiff" => ImageFormat::Tiff,
        _ => return None,
    })
}

/// The HDR images [`sniff`] recognises but this build has no decoder for (#394): exactly OpenEXR
/// and Radiance RGBE. Callers that only ask "is this an image?" must ask this too before keeping,
/// storing or uploading one — recognition grants no permission. The set is deliberately narrow:
/// AVIF/HEIC/HEIF have their own deferred-storage behaviour and stay outside it.
pub fn is_undecoded_image(mime: &str) -> bool {
    matches!(mime, "image/x-exr" | "image/vnd.radiance")
}

fn meta_of(mime: &'static str, decoder: &impl ImageDecoder, color_tag: Option<ColorTag>) -> ImageMeta {
    let (width, height) = decoder.dimensions();
    let stored = decoder.original_color_type();
    let decoded = decoder.color_type();
    let channels = decoded.channel_count();
    let color = match (channels, decoded.has_alpha()) {
        (1, _) => ColorModel::Gray,
        (2, _) => ColorModel::GrayAlpha,
        (_, false) => ColorModel::Rgb,
        (_, true) => ColorModel::Rgba,
    };
    let bits_per_channel = match stored {
        image::ExtendedColorType::L1 | image::ExtendedColorType::La1 => 1,
        image::ExtendedColorType::L2 | image::ExtendedColorType::La2 => 2,
        image::ExtendedColorType::L4 | image::ExtendedColorType::La4 => 4,
        other => {
            let bits = other.bits_per_pixel();
            let per = bits.checked_div(u16::from(other.channel_count())).unwrap_or(8);
            u8::try_from(per).unwrap_or(8)
        }
    };
    ImageMeta { mime, width, height, color, bits_per_channel, has_alpha: decoded.has_alpha(), color_tag }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use image::{ImageBuffer, Luma, Rgb, Rgba};

    pub(crate) fn png_rgba(w: u32, h: u32) -> Vec<u8> {
        let img = ImageBuffer::from_fn(w, h, |x, y| Rgba([x as u8, y as u8, 128, 200]));
        encode(DynamicImage::ImageRgba8(img), ImageFormat::Png)
    }

    fn encode(img: DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    #[test]
    fn encodes_png_round_trip_and_checks_sizes() {
        let rgba: Vec<u8> = (0..4 * 3 * 4).map(|i| i as u8).collect();
        let png = encode_png(4, 3, &rgba, &Limits::default()).unwrap();
        let (meta, img) = decode_image(&png, &Limits::default()).unwrap();
        assert_eq!((meta.width, meta.height), (4, 3));
        assert_eq!(img.to_rgba8().into_raw(), rgba);
        assert!(encode_png(4, 3, &rgba[1..], &Limits::default()).is_err(), "wrong buffer size");
        assert!(encode_png(0, 3, &[], &Limits::default()).is_err());
        assert!(encode_png(u32::MAX, u32::MAX, &[], &Limits::default()).is_err(), "no overflow, no allocation");
    }

    #[test]
    fn probes_png_without_decoding() {
        let meta = probe_image(&png_rgba(40, 30), &Limits::default()).unwrap();
        assert_eq!(meta.mime, "image/png");
        assert_eq!((meta.width, meta.height), (40, 30));
        assert_eq!(meta.color, ColorModel::Rgba);
        assert_eq!(meta.bits_per_channel, 8);
        assert!(meta.has_alpha);
    }

    #[test]
    fn decodes_each_supported_format() {
        let rgb = DynamicImage::ImageRgb8(ImageBuffer::from_fn(8, 6, |x, _| Rgb([x as u8 * 30, 0, 0])));
        for (format, mime) in [
            (ImageFormat::Png, "image/png"),
            (ImageFormat::Jpeg, "image/jpeg"),
            (ImageFormat::Gif, "image/gif"),
            (ImageFormat::WebP, "image/webp"),
            (ImageFormat::Bmp, "image/bmp"),
            (ImageFormat::Tiff, "image/tiff"),
        ] {
            let source = if format == ImageFormat::Gif { DynamicImage::ImageRgba8(rgb.to_rgba8()) } else { rgb.clone() };
            let bytes = encode(source, format);
            let (meta, img) = decode_image(&bytes, &Limits::default()).unwrap();
            assert_eq!(meta.mime, mime);
            assert_eq!((img.width(), img.height()), (8, 6), "{mime}");
        }
    }

    #[test]
    fn gray_16_bit_metadata() {
        let img = ImageBuffer::from_fn(4, 4, |x, _| Luma([x as u16 * 1000]));
        let meta = probe_image(&encode(DynamicImage::ImageLuma16(img), ImageFormat::Png), &Limits::default()).unwrap();
        assert_eq!(meta.color, ColorModel::Gray);
        assert_eq!(meta.bits_per_channel, 16);
        assert!(!meta.has_alpha);
    }

    #[test]
    fn input_size_cap() {
        let bytes = png_rgba(4, 4);
        let limits = Limits { max_input_bytes: 10, ..Limits::default() };
        assert!(matches!(decode_image(&bytes, &limits), Err(MediaError::TooLarge { limit: 10, .. })));
    }

    #[test]
    fn dimension_caps() {
        let bytes = png_rgba(100, 20);
        let narrow = Limits { max_width: 50, ..Limits::default() };
        assert!(matches!(probe_image(&bytes, &narrow), Err(MediaError::LimitExceeded(_))));
        let short = Limits { max_height: 10, ..Limits::default() };
        assert!(matches!(decode_image(&bytes, &short), Err(MediaError::LimitExceeded(_))));
    }

    #[test]
    fn huge_header_is_refused_before_allocating() {
        // A PNG whose header claims 100000×100000 pixels but carries no data: must be refused by
        // the limits, not by trying to allocate 40 GB.
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = b"IHDR".to_vec();
        ihdr.extend_from_slice(&100_000u32.to_be_bytes());
        ihdr.extend_from_slice(&100_000u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        bytes.extend_from_slice(&13u32.to_be_bytes());
        bytes.extend_from_slice(&ihdr);
        bytes.extend_from_slice(&crc32(&ihdr).to_be_bytes());
        assert!(matches!(decode_image(&bytes, &Limits::default()), Err(MediaError::LimitExceeded(_))));
        let roomy = Limits { max_width: u32::MAX, max_height: u32::MAX, ..Limits::default() };
        assert!(decode_image(&bytes, &roomy).is_err());
    }

    #[test]
    fn allocation_cap_applies_to_every_format() {
        let rgba = DynamicImage::ImageRgba8(ImageBuffer::from_fn(1024, 1024, |x, y| Rgba([x as u8, y as u8, 3, 255])));
        let tight = Limits { max_alloc: 1024 * 1024, ..Limits::default() };
        for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::Gif, ImageFormat::WebP, ImageFormat::Bmp, ImageFormat::Tiff] {
            let source = if format == ImageFormat::Jpeg { DynamicImage::ImageRgb8(rgba.to_rgb8()) } else { rgba.clone() };
            let bytes = encode(source, format);
            assert!(matches!(decode_image(&bytes, &tight), Err(MediaError::LimitExceeded(_))), "{format:?}");
            assert!(matches!(probe_image(&bytes, &tight), Err(MediaError::LimitExceeded(_))), "{format:?}");
            assert!(decode_image(&bytes, &Limits::default()).is_ok(), "{format:?}");
        }
    }

    #[test]
    fn bmp_header_claiming_a_huge_image_is_refused_before_allocating() {
        // A 54-byte BMP header for 16000×16000 at 32 bpp (1 GB of pixels) with no pixel data.
        let mut bmp = b"BM".to_vec();
        bmp.extend_from_slice(&54u32.to_le_bytes()); // file size (a lie)
        bmp.extend_from_slice(&[0; 4]);
        bmp.extend_from_slice(&54u32.to_le_bytes()); // pixel data offset
        bmp.extend_from_slice(&40u32.to_le_bytes()); // BITMAPINFOHEADER
        bmp.extend_from_slice(&16_000i32.to_le_bytes());
        bmp.extend_from_slice(&16_000i32.to_le_bytes());
        bmp.extend_from_slice(&1u16.to_le_bytes());
        bmp.extend_from_slice(&32u16.to_le_bytes());
        bmp.extend_from_slice(&[0; 24]);
        let limits = Limits { max_alloc: 64 * 1024 * 1024, ..Limits::default() };
        assert!(matches!(decode_image(&bmp, &limits), Err(MediaError::LimitExceeded(_))));
    }

    #[test]
    fn webp_exif_claim_beyond_input_is_not_read() {
        use image::ImageEncoder;
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut bytes);
        encoder.set_exif_metadata(b"MM\0*\0\0\0\x08\0\0\0\0".to_vec()).unwrap();
        encoder.write_image(&[7; 2 * 3 * 3], 2, 3, image::ExtendedColorType::Rgb8).unwrap();
        let exif = bytes.windows(4).position(|chunk| chunk == b"EXIF").unwrap();
        // 8 MiB is below the default decoder allocation limit but vastly exceeds this file.
        bytes[exif + 4..exif + 8].copy_from_slice(&(8 * 1024 * 1024u32).to_le_bytes());
        assert!(bytes.len() < 1024);
        assert!(!color::webp_exif_fits(&bytes));
        let meta = probe_image(&bytes, &Limits::default()).unwrap();
        assert_eq!((meta.width, meta.height), (2, 3));
        let (decoded_meta, decoded) = decode_image(&bytes, &Limits::default()).unwrap();
        assert_eq!(decoded_meta, meta);
        assert_eq!((decoded.width(), decoded.height()), (2, 3));
    }

    #[test]
    fn webp_late_exif_preserves_orientation_past_colour_walk_budget() {
        use image::ImageEncoder;
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut bytes);
        let mut exif = b"MM\0*\0\0\0\x08\0\x01".to_vec();
        exif.extend_from_slice(&[0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0]);
        encoder.set_exif_metadata(exif).unwrap();
        encoder.write_image(&[7; 2 * 3 * 3], 2, 3, image::ExtendedColorType::Rgb8).unwrap();
        let exif_at = bytes.windows(4).position(|part| part == b"EXIF").unwrap();
        let junk = [b'J', b'U', b'N', b'K', 0, 0, 0, 0].repeat(4097);
        bytes.splice(exif_at..exif_at, junk);
        let riff_size = u32::try_from(bytes.len() - 8).unwrap();
        bytes[4..8].copy_from_slice(&riff_size.to_le_bytes());
        assert!(color::webp_exif_fits(&bytes));
        let meta = probe_image(&bytes, &Limits::default()).unwrap();
        assert_eq!((meta.width, meta.height), (3, 2));
    }

    #[test]
    fn exif_orientation_is_applied() {
        // A 4×2 JPEG tagged "rotate 90° clockwise" (EXIF orientation 6) decodes as 2×4.
        let img = DynamicImage::ImageRgb8(ImageBuffer::from_fn(4, 2, |x, _| Rgb([x as u8 * 60, 0, 0])));
        let plain = encode(img, ImageFormat::Jpeg);
        let mut exif = b"Exif\0\0MM\0*\0\0\0\x08\0\x01".to_vec();
        exif.extend_from_slice(&[0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0]);
        let len = u16::try_from(exif.len() + 2).unwrap();
        let mut tagged = plain[..2].to_vec();
        tagged.extend_from_slice(&[0xFF, 0xE1]);
        tagged.extend_from_slice(&len.to_be_bytes());
        tagged.extend_from_slice(&exif);
        tagged.extend_from_slice(&plain[2..]);
        let meta = probe_image(&tagged, &Limits::default()).unwrap();
        assert_eq!((meta.width, meta.height), (2, 4));
        assert!(image_requires_orientation(&tagged, &Limits::default()).unwrap());
        assert!(!image_requires_orientation(&plain, &Limits::default()).unwrap());
        let (_, decoded) = decode_image(&tagged, &Limits::default()).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (2, 4));
    }

    #[test]
    fn non_images_and_garbage_are_errors() {
        let l = Limits::default();
        assert_eq!(decode_image(b"", &l).unwrap_err(), MediaError::Unrecognized);
        assert_eq!(decode_image(b"%PDF-1.7", &l).unwrap_err(), MediaError::Unsupported { mime: "application/pdf" });
        assert_eq!(probe_image(b"\0\0\0\x1cftypavif\0", &l).unwrap_err(), MediaError::Unsupported { mime: "image/avif" });
        assert_eq!(decode_image(b"hello", &l).unwrap_err(), MediaError::Unsupported { mime: "text/plain" });
        assert!(matches!(decode_image(b"\x89PNG\r\n\x1a\nnot really", &l), Err(MediaError::Decode(_))));
    }

    /// A PNG's colour chunks decide its tag (#393), and both probes read them alike. EXIF with no
    /// colour chunk leaves the tag unknown; so do the formats whose colour signals aren't read.
    #[test]
    fn png_colour_chunks_decide_the_tag_and_unread_formats_stay_unknown() {
        let chunk = |kind: &[u8; 4], data: &[u8]| {
            let mut chunk = (data.len() as u32).to_be_bytes().to_vec();
            chunk.extend_from_slice(kind);
            chunk.extend_from_slice(data);
            chunk.extend_from_slice(&crc32(&chunk[4..]).to_be_bytes());
            chunk
        };
        let with_chunk = |kind: &[u8; 4], data: &[u8]| {
            let png = png_rgba(3, 2);
            // After the signature and the 25-byte IHDR chunk.
            [&png[..33], &chunk(kind, data)[..], &png[33..]].concat()
        };
        let after_image_data = |kind: &[u8; 4], data: &[u8]| {
            let png = png_rgba(3, 2);
            // Before the 12-byte IEND chunk.
            let at = png.len() - 12;
            [&png[..at], &chunk(kind, data)[..], &png[at..]].concat()
        };
        let cases = [
            (png_rgba(3, 2), Some(ColorTag::Untagged)),
            (with_chunk(b"sRGB", &[0]), Some(ColorTag::Srgb)),
            (with_chunk(b"gAMA", &45_455u32.to_be_bytes()), Some(ColorTag::Other)),
            (with_chunk(b"cICP", &[9, 16, 0, 1]), Some(ColorTag::Other)),
            (with_chunk(b"eXIf", b"MM\0*\0\0\0\x08\0\0"), None),
            (with_chunk(b"tEXt", b"Comment\0hello"), Some(ColorTag::Untagged)),
            // EXIF may follow the image data, and profiles may hide in text chunks.
            (after_image_data(b"eXIf", b"MM\0*\0\0\0\x08\0\0"), None),
            (with_chunk(b"zTXt", b"Raw profile type icc\0\0x"), Some(ColorTag::IccProfile)),
            (with_chunk(b"tEXt", b"Raw profile type exif\0\nexif\n"), None),
            (with_chunk(b"tEXt", b"Raw"), Some(ColorTag::Untagged)),
            // sRGB with its gAMA/cHRM fallbacks is still sRGB.
            (
                [&with_chunk(b"gAMA", &45_455u32.to_be_bytes())[..33], &chunk(b"sRGB", &[0])[..], &with_chunk(b"gAMA", &45_455u32.to_be_bytes())[33..]]
                    .concat(),
                Some(ColorTag::Srgb),
            ),
        ];
        for (bytes, tag) in cases {
            let meta = probe_image(&bytes, &Limits::default()).unwrap();
            assert_eq!(meta.color_tag, tag);
            let read = super::probe_image_reader(Cursor::new(bytes.clone()), bytes.len() as u64, &Limits::default()).unwrap();
            assert_eq!(read, meta);
        }
        let rgb = DynamicImage::ImageRgb8(ImageBuffer::from_fn(4, 4, |x, _| Rgb([x as u8, 0, 0])));
        for format in [ImageFormat::Bmp, ImageFormat::Tiff, ImageFormat::Gif] {
            let source = if format == ImageFormat::Gif { DynamicImage::ImageRgba8(rgb.to_rgba8()) } else { rgb.clone() };
            assert_eq!(probe_image(&encode(source, format), &Limits::default()).unwrap().color_tag, None, "{format:?}");
        }
        for format in [ImageFormat::Jpeg, ImageFormat::WebP] {
            assert_eq!(probe_image(&encode(rgb.clone(), format), &Limits::default()).unwrap().color_tag, Some(ColorTag::Untagged), "{format:?}");
        }
    }

    /// A JPEG's APP markers decide its tag: a damaged profile still counts as a profile, and EXIF
    /// leaves the tag unknown (#393).
    #[test]
    fn jpeg_markers_decide_the_tag_even_when_the_profile_is_damaged() {
        let rgb = DynamicImage::ImageRgb8(ImageBuffer::from_fn(8, 8, |x, y| Rgb([x as u8, y as u8, 0])));
        let plain = encode(rgb, ImageFormat::Jpeg);
        let with_segment = |code: u8, body: &[u8]| {
            let mut segment = vec![0xff, code];
            segment.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
            segment.extend_from_slice(body);
            [&plain[..2], &segment[..], &plain[2..]].concat()
        };
        let cases = [
            // Sequence number 0 of 0 chunks: the decoder can't assemble it.
            (with_segment(0xe2, b"ICC_PROFILE\0\0\0junk"), Some(ColorTag::IccProfile)),
            (with_segment(0xe1, b"Exif\0\0MM\0*\0\0\0\x08\0\0"), None),
            (with_segment(0xe1, b"http://ns.adobe.com/xap/1.0/\0<x/>"), Some(ColorTag::Untagged)),
            (with_segment(0xe2, b"ICC"), Some(ColorTag::Untagged)),
        ];
        for (bytes, tag) in cases {
            let meta = probe_image(&bytes, &Limits::default()).unwrap();
            assert_eq!(meta.color_tag, tag);
            let read = super::probe_image_reader(Cursor::new(bytes.clone()), bytes.len() as u64, &Limits::default()).unwrap();
            assert_eq!(read, meta);
        }
    }

    #[test]
    fn truncated_and_mutated_images_never_panic() {
        let limits = Limits::default();
        let rgb = DynamicImage::ImageRgb8(ImageBuffer::from_fn(16, 16, |x, y| Rgb([x as u8, y as u8, 7])));
        let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::Gif, ImageFormat::WebP, ImageFormat::Bmp, ImageFormat::Tiff] {
            let source = if format == ImageFormat::Gif { DynamicImage::ImageRgba8(rgb.to_rgba8()) } else { rgb.clone() };
            let good = encode(source, format);
            for cut in 0..good.len() {
                let _ = decode_image(&good[..cut], &limits);
            }
            for _ in 0..300 {
                let mut bad = good.clone();
                for _ in 0..1 + next() % 8 {
                    let i = (next() % bad.len() as u64) as usize;
                    bad[i] = next() as u8;
                }
                let _ = decode_image(&bad, &limits);
            }
        }
    }

    /// CRC-32 (IEEE) for building PNG chunks in tests.
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }
}

#[cfg(test)]
mod hdr394_unsupported {
    use super::*;
    use std::io::Cursor;
    #[test]
    fn hdr394_probe_and_decode_are_explicitly_unsupported() {
        for (bytes, mime) in [
            (b"\x76\x2f\x31\x01".as_slice(), "image/x-exr"),
            (b"#?RGBE\n".as_slice(), "image/vnd.radiance"),
            (b"#?RADIANCE\n".as_slice(), "image/vnd.radiance"),
        ] {
            assert_eq!(probe_image(bytes, &Limits::default()).unwrap_err(), MediaError::Unsupported { mime });
            assert_eq!(decode_image(bytes, &Limits::default()).unwrap_err(), MediaError::Unsupported { mime });
            // #147 added a streaming header probe for lazily loaded assets, after this refusal was
            // written: it shares the sniff/decodable_format gate, so a stored HDR asset is refused
            // as unsupported here too, never read as a decodable image.
            let length = u64::try_from(bytes.len()).unwrap();
            assert_eq!(probe_image_reader(Cursor::new(bytes), length, &Limits::default()).unwrap_err(), MediaError::Unsupported { mime });
        }
    }

    /// What recognition does *not* grant: the predicate callers use to keep refusing an HDR image
    /// when all they can ask is "is this an image?". Pinned in both directions, because a set that
    /// quietly grows (or shrinks) silently reclassifies every provider path that uses it.
    #[test]
    fn hdr394_recognition_grants_no_permission_to_keep_or_upload() {
        // Every HDR signature sniff() recognises must be in the set, so no recognised HDR image
        // can reach a caller that only filters on MediaKind::Image.
        for bytes in [b"\x76\x2f\x31\x01".as_slice(), b"#?RGBE\n".as_slice(), b"#?RADIANCE\n".as_slice()] {
            let sniffed = sniff(bytes).unwrap();
            assert_eq!(sniffed.kind, MediaKind::Image);
            assert!(is_undecoded_image(sniffed.mime), "recognised but unfilterable: {}", sniffed.mime);
        }
        // Nothing else is in it: the decodable formats, and the deferred-storage image formats
        // (which providers already upload today), keep behaving exactly as before #394.
        for mime in [
            "image/png",
            "image/jpeg",
            "image/gif",
            "image/webp",
            "image/bmp",
            "image/tiff",
            "image/avif",
            "image/heic",
            "image/heif",
            "image/aces",
            "image/svg+xml",
            "video/mp4",
            "audio/mpeg",
            "text/plain",
            "application/pdf",
            "",
        ] {
            assert!(!is_undecoded_image(mime), "{mime} must not be refused as an undecoded image");
        }
        for mime in ["image/x-exr", "image/vnd.radiance"] {
            assert_eq!(decodable_format(mime), None, "{mime} is in both sets");
        }
    }
}
