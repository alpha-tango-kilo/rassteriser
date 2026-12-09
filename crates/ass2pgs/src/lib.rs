//! Convert ASS subtitle tracks in Matroska files to PGS bitmap subtitles.
//!
//! [`mkv`] reads the tracks, subtitle blocks and attached fonts.

pub mod error;
pub mod mkv;

pub use error::{Error, Result};
