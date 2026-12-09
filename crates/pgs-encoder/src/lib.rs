//! A writer for HDMV Presentation Graphic Stream (PGS) subtitles, the bitmap
//! subtitle format used on Blu-ray and stored in `.sup` files and Matroska
//! `S_HDMV/PGS` tracks.
//!
//! A PGS stream is a sequence of *display sets*, each made of segments: a
//! presentation composition (PCS) saying what is on screen, window
//! definitions (WDS), a palette (PDS), run-length encoded objects (ODS) and an
//! END marker. [`segment`] serialises those and [`rle`] encodes object
//! bitmaps. Objects use palettes of up to 255 limited-range YCbCr colours:
//! [`quantize()`] reduces RGBA images to a palette and [`color`] converts the
//! palette. [`layout`] picks the screen regions to encode, and [`Encoder`]
//! puts it all together.

pub mod color;
pub mod encoder;
pub mod error;
pub mod image;
pub mod layout;
pub mod quantize;
pub mod rle;
pub mod segment;

pub use color::ColorMatrix;
pub use encoder::{Encoder, EncoderConfig};
pub use error::{Error, Result};
pub use image::{IndexedImage, Rgba, RgbaImage};
pub use quantize::{QuantizeOptions, quantize};
pub use segment::FrameRate;
