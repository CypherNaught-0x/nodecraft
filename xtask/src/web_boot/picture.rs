//! Whether a screenshot shows anything.

use std::collections::HashMap;

/// A page counts as drawn from this share of pixels off its background colour, and this many
/// colours: a cleared canvas has one, and a bar or two with no text in them a handful.
const MIN_DRAWN: f64 = 0.01;
const MIN_COLOURS: usize = 32;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Picture {
    colours: usize,
    /// The share of pixels that aren't the most common colour.
    drawn: f64,
}

impl Picture {
    pub fn read(png: &[u8]) -> Result<Self, String> {
        let image = image::load_from_memory_with_format(png, image::ImageFormat::Png).map_err(|e| format!("can't read Chrome's screenshot: {e}"))?;
        let mut counts: HashMap<[u8; 3], usize> = HashMap::new();
        for pixel in image.to_rgb8().pixels() {
            *counts.entry(pixel.0).or_default() += 1;
        }
        let total: usize = counts.values().sum();
        let background = counts.values().max().copied().unwrap_or_default();
        if total == 0 {
            return Err("Chrome's screenshot is empty".into());
        }
        Ok(Self { colours: counts.len(), drawn: total.saturating_sub(background) as f64 / total as f64 })
    }

    pub fn blank(&self) -> bool {
        self.drawn < MIN_DRAWN || self.colours < MIN_COLOURS
    }
}

impl std::fmt::Display for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} colours, {:.1}% of the page off its background", self.colours, self.drawn * 100.0)
    }
}
