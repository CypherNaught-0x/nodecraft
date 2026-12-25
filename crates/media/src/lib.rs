#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

//! NodeCraft media: media sniffing, decode/encode, thumbnails, meshes and metadata (standalone).
//!
//! Layer and allowed dependencies: `docs/architecture.md`, enforced by `cargo xtask layers`.
//!
//! Every function here takes untrusted bytes (pasted, dropped, downloaded from a provider or read
//! from a project file) and returns a [`MediaError`] rather than panicking. Decoding is capped by
//! [`Limits`]: input size, width, height and the decoder's allocations.

mod error;
mod hash;
mod image_io;
mod matroska;
mod mesh;
mod movie;
mod png_text;
mod sniff;
mod sound;
pub mod style;
/// Bounded static SVG originals and resource-free raster previews.
pub mod svg;
mod thumb;

pub use error::MediaError;
pub use hash::ContentHash;
pub use image_io::{
    ColorModel, ColorTag, Encoded, ImageMeta, Limits, MAX_IMAGE_PROBE_BYTES, RgbProfile, decode_image, decode_image_in_srgb, encode_png, encode_within,
    image_profile, image_requires_orientation, is_undecoded_image, probe_image, probe_image_reader,
};
#[cfg(any(test, feature = "fixtures"))]
pub use image_io::{display_p3_png, photo_jpeg, unusable_profile_png};
pub use mesh::{Bounds, Mesh, MeshFormat, MeshInfo, MeshLimits, decode_mesh, decode_mesh_as, encode_glb, encode_obj, encode_stl, probe_mesh};
pub use movie::{MovieInfo, probe_movie};
pub use png_text::{PngText, PngTextWriter, is_png, png_texts};
pub use sniff::{MediaKind, Sniffed, sniff};
pub use sound::{SoundInfo, probe_sound};
pub use thumb::{Thumbnail, ThumbnailCache, fit_within, pixels, thumbnail};

/// The `image` crate this API is built on, so callers use the same version of [`image::DynamicImage`].
pub use image;
pub use image::DynamicImage;

/// PDF documents: page count, pages as images, page text (#113).
#[cfg(feature = "pdf")]
mod document;
#[cfg(feature = "fixtures")]
pub use document::fixture as pdf_fixture;
#[cfg(feature = "pdf")]
pub use document::{Document, DocumentInfo, DocumentLimits, PageImage, PageRegion, Reader, images_to_pdf, probe_document};

/// Bounded native FFmpeg service (external tools are never bundled).
#[cfg(feature = "video")]
pub mod video;

/// The tool an opt-in test runs, from the environment variable `name` (`NODECRAFT_VIDEO_TEST_FFMPEG`
/// or `NODECRAFT_VIDEO_TEST_FFPROBE`). Without it the error says what to set.
#[cfg(all(any(test, feature = "fixtures"), not(target_arch = "wasm32")))]
pub fn video_test_tool(name: &str) -> Result<std::path::PathBuf, String> {
    let path = std::env::var_os(name).map(std::path::PathBuf::from).filter(|path| path.is_absolute());
    path.ok_or_else(|| format!("this test runs a real FFmpeg: set {name} to the absolute path of the tool, or leave the ignored tests out"))
}
