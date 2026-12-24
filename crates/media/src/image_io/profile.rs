//! Embedded RGB colour profiles, converted to sRGB as an image is decoded.
//!
//! `moxcms` reads the ICC profile; the pixels are converted here with plain scalar tables, so every
//! machine (and the browser) makes the same ones. Only profiles made of three primaries and three
//! curves are applied (Display P3, Adobe RGB and the like). Lookup-table, grey and CMYK profiles
//! and HDR curves are left alone: the image is then read as sRGB, as one without a profile is.
use image::DynamicImage;
use moxcms::{ColorProfile, DataColorSpace, ToneReprCurve, TransferCharacteristics};

/// Largest profile read, in bytes. Matrix profiles are a few KiB; larger ones carry tables.
pub(super) const MAX_PROFILE_BYTES: usize = 256 * 1024;
/// The curve entries a profile may hold.
const MAX_CURVE_POINTS: usize = 8 * 1024;
/// The steps the sRGB curve is tabulated at. At its steepest (near black) one step is a twentieth
/// of an 8-bit level.
const ENCODE_STEPS: usize = 65_536;

/// An RGB profile [`decode_image_in_srgb`](super::decode_image_in_srgb) converts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RgbProfile {
    /// Already sRGB: the pixels are left as they are.
    Srgb,
    DisplayP3,
    AdobeRgb,
    ProPhotoRgb,
    Rec2020,
    /// Another profile made of primaries and curves.
    Other,
}

/// A profile ready to convert with.
pub(super) struct Source {
    pub(super) name: RgbProfile,
    /// Each channel's 8-bit value as light.
    curves: [Curve; 3],
    /// Linear light in the profile's primaries to linear sRGB.
    matrix: [[f32; 3]; 3],
}

struct Curve {
    byte: Vec<f32>,
    word: Box<dyn moxcms::ToneCurveEvaluator + Send + Sync>,
}

impl Curve {
    fn new(curve: &ToneReprCurve) -> Option<Self> {
        let word = curve.make_linear_evaluator().ok()?;
        let byte: Vec<f32> = (0..=255u8).map(|v| word.evaluate_value(f32::from(v) / 255.0)).collect();
        byte.iter().all(|v| v.is_finite()).then_some(Self { byte, word })
    }

    fn byte(&self, value: u8) -> f32 {
        self.byte.get(usize::from(value)).copied().unwrap_or(0.0)
    }

    fn word(&self, value: u16) -> f32 {
        let light = self.word.evaluate_value(f32::from(value) / 65_535.0);
        if light.is_finite() { light } else { 0.0 }
    }
}

/// Linear light as the sRGB curve encodes it.
fn encode(light: f32) -> f32 {
    if light <= 0.003_130_8 { light * 12.92 } else { 1.055 * light.powf(1.0 / 2.4) - 0.055 }
}

fn decode(value: f32) -> f32 {
    if value <= 0.040_45 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
}

impl Source {
    /// The profile in `icc`, when it is one this build applies.
    pub(super) fn read(icc: &[u8]) -> Option<Self> {
        if icc.len() > MAX_PROFILE_BYTES {
            return None;
        }
        let options =
            moxcms::ParsingOptions { max_profile_size: MAX_PROFILE_BYTES + 1, max_allowed_clut_size: 256 * 1024, max_allowed_trc_size: MAX_CURVE_POINTS };
        let profile = ColorProfile::new_from_slice_with_options(icc, options).ok()?;
        if profile.color_space != DataColorSpace::Rgb || profile.pcs != DataColorSpace::Xyz {
            return None;
        }
        // A PQ or HLG picture needs tone mapping, not only a conversion.
        if profile.cicp.is_some_and(|c| matches!(c.transfer_characteristics, TransferCharacteristics::Smpte2084 | TransferCharacteristics::Hlg)) {
            return None;
        }
        let srgb = ColorProfile::new_srgb();
        let matrix = profile.transform_matrix(&srgb).v.map(|row| row.map(|v| v as f32));
        // The primaries of a real profile add up to its white; anything far off is damaged.
        if !matrix.iter().all(|row| row.iter().all(|v| v.is_finite() && v.abs() < 16.0) && (row.iter().sum::<f32>() - 1.0).abs() < 0.1) {
            return None;
        }
        let curves = [Curve::new(profile.red_trc.as_ref()?)?, Curve::new(profile.green_trc.as_ref()?)?, Curve::new(profile.blue_trc.as_ref()?)?];
        let name = name(&profile, &srgb, &curves);
        Some(Self { name, curves, matrix })
    }

    fn light(&self, r: f32, g: f32, b: f32) -> [f32; 3] {
        self.matrix.map(|[x, y, z]| (x * r + y * g + z * b).clamp(0.0, 1.0))
    }

    /// Converts `image`'s colours to sRGB in place, alpha untouched. A grey image has none.
    pub(super) fn convert(&self, image: &mut DynamicImage) {
        if self.name == RgbProfile::Srgb {
            return;
        }
        match image {
            DynamicImage::ImageRgb8(i) => self.bytes(i, 3),
            DynamicImage::ImageRgba8(i) => self.bytes(i, 4),
            DynamicImage::ImageRgb16(i) => self.words(i, 3),
            DynamicImage::ImageRgba16(i) => self.words(i, 4),
            _ => {}
        }
    }

    fn bytes(&self, pixels: &mut [u8], channels: usize) {
        let [red, green, blue] = &self.curves;
        let steps = ENCODE_STEPS as f32;
        let table: Vec<u8> = (0..=ENCODE_STEPS).map(|i| (encode(i as f32 / steps) * 255.0).round() as u8).collect();
        // Photos repeat colours; the last one answers for a flat area.
        let mut last = ([0u8; 3], [0u8; 3]);
        last.1 = self.light(red.byte(0), green.byte(0), blue.byte(0)).map(|v| table.get((v * steps).round() as usize).copied().unwrap_or(0));
        for pixel in pixels.chunks_exact_mut(channels) {
            let [r, g, b, ..] = pixel else { continue };
            let source = [*r, *g, *b];
            if source != last.0 {
                let light = self.light(red.byte(source[0]), green.byte(source[1]), blue.byte(source[2]));
                last = (source, light.map(|v| table.get((v * steps).round() as usize).copied().unwrap_or(255)));
            }
            [*r, *g, *b] = last.1;
        }
    }

    fn words(&self, pixels: &mut [u16], channels: usize) {
        let [red, green, blue] = &self.curves;
        for pixel in pixels.chunks_exact_mut(channels) {
            let [r, g, b, ..] = pixel else { continue };
            let light = self.light(red.word(*r), green.word(*g), blue.word(*b));
            [*r, *g, *b] = light.map(|v| (encode(v) * 65_535.0).round() as u16);
        }
    }
}

/// The well-known profile `profile` is, judged by its primaries (and, for sRGB, its curve: that
/// decides whether there is anything to convert).
fn name(profile: &ColorProfile, srgb: &ColorProfile, curves: &[Curve; 3]) -> RgbProfile {
    let near = |known: &ColorProfile| {
        let (a, b) = (profile.colorant_matrix().v, known.colorant_matrix().v);
        a.iter().flatten().zip(b.iter().flatten()).all(|(a, b)| (a - b).abs() < 0.003)
    };
    if near(srgb) {
        let same =
            curves.iter().all(|curve| curve.byte.iter().zip(0..=255u8).all(|(light, v)| (encode(*light) - encode(decode(f32::from(v) / 255.0))).abs() < 0.004));
        return if same { RgbProfile::Srgb } else { RgbProfile::Other };
    }
    [
        (ColorProfile::new_display_p3(), RgbProfile::DisplayP3),
        (ColorProfile::new_adobe_rgb(), RgbProfile::AdobeRgb),
        (ColorProfile::new_pro_photo_rgb(), RgbProfile::ProPhotoRgb),
        (ColorProfile::new_bt2020(), RgbProfile::Rec2020),
    ]
    .into_iter()
    .find(|(known, _)| near(known))
    .map_or(RgbProfile::Other, |(_, name)| name)
}

#[cfg(any(test, feature = "fixtures"))]
pub fn display_p3_png(width: u32, height: u32, rgb: [u8; 3]) -> Option<Vec<u8>> {
    use image::{ImageEncoder, codecs::png::PngEncoder};
    let mut out = Vec::new();
    let mut encoder = PngEncoder::new(&mut out);
    encoder.set_icc_profile(ColorProfile::new_display_p3().encode().ok()?).ok()?;
    let pixels = rgb.repeat(usize::try_from(width.checked_mul(height)?).ok()?);
    encoder.write_image(&pixels, width, height, image::ExtendedColorType::Rgb8).ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_io::{Limits, decode_image, decode_image_in_srgb, image_profile};
    use image::{ExtendedColorType, ImageEncoder, codecs::jpeg::JpegEncoder, codecs::png::PngEncoder, codecs::webp::WebPEncoder};

    pub(crate) fn png(profile: &[u8], rgba: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = PngEncoder::new(&mut out);
        encoder.set_icc_profile(profile.to_vec()).unwrap();
        encoder.write_image(rgba, rgba.len() as u32 / 4, 1, ExtendedColorType::Rgba8).unwrap();
        out
    }

    fn pixels(bytes: &[u8]) -> Vec<u8> {
        decode_image_in_srgb(bytes, &Limits::default()).unwrap().1.into_rgba8().into_raw()
    }

    fn close(actual: &[u8], expected: &[u8]) {
        assert_eq!(actual.len(), expected.len());
        assert!(actual.iter().zip(expected).all(|(a, b)| a.abs_diff(*b) <= 1), "{actual:?} is not {expected:?}");
    }

    /// Expected values worked out from the published primaries (CSS Color 4's Display P3 and
    /// Adobe RGB matrices and curves), not by this code.
    #[test]
    fn display_p3_and_adobe_rgb_become_srgb_and_keep_neutrals_and_alpha() {
        let p3 = ColorProfile::new_display_p3().encode().unwrap();
        let source = [255, 255, 255, 255, 0, 0, 0, 255, 128, 128, 128, 7, 200, 100, 50, 255, 100, 150, 100, 0];
        let image = png(&p3, &source);
        assert_eq!(image_profile(&image, &Limits::default()), Some(RgbProfile::DisplayP3));
        close(&pixels(&image), &[255, 255, 255, 255, 0, 0, 0, 255, 128, 128, 128, 7, 215, 93, 31, 255, 83, 152, 95, 0]);
        // The decode that applies nothing still says what is stored.
        assert_eq!(decode_image(&image, &Limits::default()).unwrap().1.into_rgba8().into_raw(), source);

        let adobe = ColorProfile::new_adobe_rgb().encode().unwrap();
        let image = png(&adobe, &[255, 255, 255, 255, 128, 128, 128, 255, 200, 100, 50, 255]);
        assert_eq!(image_profile(&image, &Limits::default()), Some(RgbProfile::AdobeRgb));
        close(&pixels(&image), &[255, 255, 255, 255, 129, 129, 129, 255, 227, 100, 42, 255]);
    }

    #[test]
    fn every_known_profile_is_named_and_srgb_changes_nothing() {
        for (profile, name) in [
            (ColorProfile::new_srgb(), RgbProfile::Srgb),
            (ColorProfile::new_display_p3(), RgbProfile::DisplayP3),
            (ColorProfile::new_adobe_rgb(), RgbProfile::AdobeRgb),
            (ColorProfile::new_pro_photo_rgb(), RgbProfile::ProPhotoRgb),
            (ColorProfile::new_bt2020(), RgbProfile::Rec2020),
            (ColorProfile::new_dci_p3(), RgbProfile::Other),
        ] {
            let icc = profile.encode().unwrap();
            assert_eq!(Source::read(&icc).map(|s| s.name), Some(name));
        }
        let every: Vec<u8> = (0..=255u8).flat_map(|v| [v, 255 - v, v / 2, v]).collect();
        assert_eq!(pixels(&png(&ColorProfile::new_srgb().encode().unwrap(), &every)), every);
    }

    #[test]
    fn jpeg_webp_and_sixteen_bit_images_are_converted_too() {
        let p3 = ColorProfile::new_display_p3().encode().unwrap();
        let rgb = [200u8, 100, 50].repeat(64);
        let mut jpeg = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut jpeg, 100);
        encoder.set_icc_profile(p3.clone()).unwrap();
        encoder.write_image(&rgb, 8, 8, ExtendedColorType::Rgb8).unwrap();
        let mut webp = Vec::new();
        let mut encoder = WebPEncoder::new_lossless(&mut webp);
        encoder.set_icc_profile(p3.clone()).unwrap();
        encoder.write_image(&rgb, 8, 8, ExtendedColorType::Rgb8).unwrap();
        for bytes in [&jpeg, &webp] {
            assert_eq!(image_profile(bytes, &Limits::default()), Some(RgbProfile::DisplayP3));
            let out = pixels(bytes);
            assert!(out[0].abs_diff(215) <= 2 && out[1].abs_diff(93) <= 2 && out[2].abs_diff(31) <= 3, "{:?}", &out[..4]);
        }
        let mut deep = DynamicImage::ImageRgb16(image::ImageBuffer::from_pixel(2, 1, image::Rgb([200 * 257, 100 * 257, 50 * 257])));
        Source::read(&p3).unwrap().convert(&mut deep);
        let first = deep.into_rgb16().get_pixel(0, 0).0;
        assert!(first[0].abs_diff(215 * 257) < 200 && first[1].abs_diff(93 * 257) < 200 && first[2].abs_diff(31 * 257) < 250, "{first:?}");
    }

    #[test]
    fn grey_lab_hdr_and_damaged_profiles_are_left_alone() {
        let hdr = ColorProfile::new_bt2020_pq().encode().unwrap();
        let grey = ColorProfile::new_gray_with_gamma(2.2).encode().unwrap();
        let p3 = ColorProfile::new_display_p3().encode().unwrap();
        let mut black = p3.clone();
        // All three primaries at the origin: no colour can come of it.
        for tag in [&b"rXYZ"[..], b"gXYZ", b"bXYZ"] {
            let at = black.windows(4).position(|w| w == tag).unwrap();
            let offset = u32::from_be_bytes(black[at + 4..at + 8].try_into().unwrap()) as usize;
            black[offset + 8..offset + 20].fill(0);
        }
        for icc in [&hdr[..], &grey, &black, b"not a profile", &[0; 128], &vec![0; MAX_PROFILE_BYTES + 1]] {
            assert!(Source::read(icc).is_none());
            let image = png(icc, &[200, 100, 50, 255]);
            assert_eq!(image_profile(&image, &Limits::default()), None);
            assert_eq!(pixels(&image), [200, 100, 50, 255]);
        }
    }

    /// Hostile bytes never panic, allocate past the caps or make a colour that isn't one.
    #[test]
    fn damaged_profiles_never_panic() {
        let good = ColorProfile::new_display_p3().encode().unwrap();
        for at in 0..good.len() {
            for value in [0, 1, 0x7f, 0x80, 0xff] {
                let mut bad = good.clone();
                bad[at] = value;
                if let Some(source) = Source::read(&bad) {
                    let mut image = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(1, 1, image::Rgb([200, 100, 50])));
                    source.convert(&mut image);
                }
            }
            let _ = Source::read(&good[..at]);
        }
    }
}
