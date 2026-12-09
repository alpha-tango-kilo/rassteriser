//! Convert ASS subtitle tracks in Matroska files to PGS bitmap subtitles.
//!
//! [`mkv`] reads the tracks, subtitle blocks and attached fonts, and
//! [`render`] draws them with libass.

pub mod error;
pub mod mkv;
pub mod render;

pub use error::{Error, Result};
