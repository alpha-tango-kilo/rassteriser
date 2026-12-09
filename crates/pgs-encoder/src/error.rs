//! Errors raised while encoding a PGS stream.

use miette::Diagnostic;
use thiserror::Error;

/// A [`Result`](std::result::Result) whose error is [`enum@Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Something that can't be represented in a PGS stream, or an I/O failure
/// while writing one.
#[derive(Debug, Error, Diagnostic)]
pub enum Error {
    /// An object's dimensions are outside what PGS allows.
    #[error("object size {width}x{height} is outside PGS limits")]
    #[diagnostic(
        code(pgs::object_size),
        help("PGS objects must be between 1x1 and 4096x4096 pixels")
    )]
    ObjectSize {
        /// Object width in pixels.
        width: usize,
        /// Object height in pixels.
        height: usize,
    },

    /// An object's run-length encoded data is too long for the 24-bit length
    /// field of its object definition.
    #[error("encoded object is {len} bytes, more than PGS can describe")]
    #[diagnostic(code(pgs::object_data_too_long))]
    ObjectDataTooLong {
        /// Length of the run-length encoded data in bytes.
        len: usize,
    },

    /// libimagequant failed to build or apply a palette.
    #[error("failed to reduce an image to a palette")]
    #[diagnostic(code(pgs::quantize))]
    Quantize(#[from] imagequant::Error),

    /// Writing the stream failed.
    #[error("failed to write PGS stream")]
    #[diagnostic(code(pgs::io))]
    Io(#[from] std::io::Error),
}
