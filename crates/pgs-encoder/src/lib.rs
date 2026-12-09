//! A writer for HDMV Presentation Graphic Stream (PGS) subtitles, the bitmap
//! subtitle format used on Blu-ray and stored in `.sup` files and Matroska
//! `S_HDMV/PGS` tracks.
//!
//! A PGS stream is a sequence of *display sets*, each made of segments: a
//! presentation composition (PCS) saying what is on screen, window
//! definitions (WDS), a palette (PDS), run-length encoded objects (ODS) and an
//! END marker. [`segment`] serialises those and [`rle`] encodes object
//! bitmaps.

pub mod error;
pub mod rle;
pub mod segment;

pub use error::{Error, Result};
