//! A safe wrapper around libass, and compositing its output into RGBA.
//!
//! A [`Library`] holds the fonts. [`Track`]s parse a script fed to them the
//! way Matroska stores it, and [`Renderer`]s draw a track at a given time.
//! Tracks and renderers borrow their library, which libass requires to
//! outlive them. None of these may be shared between threads; use one
//! library per thread.
//!
//! [`composite`] blends a rendered [`Frame`] into the full-frame
//! [`RgbaImage`](pgs_encoder::RgbaImage) the PGS encoder takes.

mod composite;
mod library;
mod renderer;
mod track;

pub use composite::composite;
pub use library::Library;
pub use renderer::{Frame, ImageRef, Images, Renderer, RendererConfig};
pub use track::{EventSpan, Track};
