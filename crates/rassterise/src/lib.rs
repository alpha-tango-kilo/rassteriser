//! Convert ASS subtitle tracks in Matroska files to PGS bitmap subtitles.
//!
//! [`mkv`] reads the tracks, subtitle blocks and attached fonts, and
//! [`render`] draws them with libass. [`timeline`] finds the frames where
//! the picture changes, and [`lang`] tells English tracks apart.
//! [`pipeline`] puts these together to write PGS streams, named by
//! [`sidecar`] when they are standalone files. [`debug`] writes the
//! rendered pictures as PNG files instead.

pub mod debug;
pub mod error;
pub mod fonts;
pub mod lang;
pub mod mkv;
pub mod pipeline;
pub mod render;
pub mod sidecar;
pub mod timeline;

pub use error::{Error, Result};
/// The PGS encoder, whose types appear in this crate's API.
pub use pgs_encoder;
