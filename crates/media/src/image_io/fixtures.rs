//! Pictures for other crates' tests.
use image::{ExtendedColorType, ImageEncoder, codecs::jpeg::JpegEncoder, codecs::png::PngEncoder};
use moxcms::ColorProfile;

fn png_with(profile: &ColorProfile, width: u32, height: u32, rgb: [u8; 3]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = PngEncoder::new(&mut out);
    let mut icc = profile.encode().ok()?;
    // Year, month, day, hour, minute, second: moxcms writes the time it is, and the picture is a different file then.
    icc.get_mut(24..36)?.copy_from_slice(&[0x07, 0xD0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0]);
    encoder.set_icc_profile(icc).ok()?;
    let pixels = rgb.repeat(usize::try_from(width.checked_mul(height)?).ok()?);
    encoder.write_image(&pixels, width, height, ExtendedColorType::Rgb8).ok()?;
    Some(out)
}

/// A one-colour PNG with an embedded Display P3 profile.
pub fn display_p3_png(width: u32, height: u32, rgb: [u8; 3]) -> Option<Vec<u8>> {
    png_with(&ColorProfile::new_display_p3(), width, height, rgb)
}

/// A small PNG with an embedded profile that isn't applied: a gray one.
pub fn unusable_profile_png() -> Option<Vec<u8>> {
    png_with(&ColorProfile::new_gray_with_gamma(2.2), 4, 4, [200, 100, 50])
}

/// A gray JPEG photo with `coded` (width, height) pixels whose header says it has `claimed`, and,
/// when `turned`, that it has to be turned a quarter to be upright, as a phone held upright writes.
pub fn photo_jpeg(coded: (u32, u32), claimed: (u16, u16), turned: bool) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new(&mut out);
    if turned {
        let mut exif = b"MM\0*\0\0\0\x08\0\x01".to_vec();
        exif.extend_from_slice(&[0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0]);
        encoder.set_exif_metadata(exif).ok()?;
    }
    let pixels = vec![128; usize::try_from(coded.0.checked_mul(coded.1)?.checked_mul(3)?).ok()?];
    encoder.write_image(&pixels, coded.0, coded.1, ExtendedColorType::Rgb8).ok()?;
    // The frame header: its marker, length and bits a sample, then the height and the width.
    let size = out.windows(2).position(|pair| pair == [0xFF, 0xC0])?.checked_add(5)?;
    let sides = [claimed.1.to_be_bytes(), claimed.0.to_be_bytes()].concat();
    out.get_mut(size..size.checked_add(4)?)?.copy_from_slice(&sides);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageDecoder, codecs::png::PngDecoder};
    use std::io::Cursor;

    /// A test that makes a picture twice has the same file twice, whatever the clock says.
    #[test]
    fn a_picture_with_a_profile_doesnt_say_when_it_was_made() {
        for png in [display_p3_png(4, 4, [200, 100, 50]).unwrap(), unusable_profile_png().unwrap()] {
            let icc = PngDecoder::new(Cursor::new(png)).unwrap().icc_profile().unwrap().unwrap();
            assert_eq!(icc[24..36], [2000u16, 1, 1, 0, 0, 0].map(u16::to_be_bytes).concat());
        }
    }
}
