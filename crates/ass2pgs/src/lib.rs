//! Convert ASS subtitle tracks in Matroska files to PGS bitmap subtitles.
//!
//! [`mkv`] reads the tracks, subtitle blocks and attached fonts, and
//! [`render`] draws them with libass. [`timeline`] finds the frames where
//! the picture changes, and [`lang`] tells English tracks apart.

pub mod error;
pub mod lang;
pub mod mkv;
pub mod render;
pub mod timeline;

pub use error::{Error, Result};
