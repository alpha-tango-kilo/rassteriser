//! Errors raised while converting subtitles.

use std::path::PathBuf;

use miette::Diagnostic;
use thiserror::Error;

/// A [`Result`](std::result::Result) whose error is [`enum@Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Something that went wrong while reading, converting or writing subtitles.
#[derive(Debug, Error, Diagnostic)]
pub enum Error {
    /// The input file couldn't be opened.
    #[error("failed to open {}", path.display())]
    #[diagnostic(code(rassterise::open))]
    Open {
        /// The file.
        path: PathBuf,
        /// Why it couldn't be opened.
        source: std::io::Error,
    },

    /// The input isn't valid Matroska, or reading it failed.
    #[error("failed to read Matroska file {}", path.display())]
    #[diagnostic(code(rassterise::demux))]
    Demux {
        /// The file.
        path: PathBuf,
        /// The demuxer's error.
        source: matroska_demuxer::DemuxError,
    },

    /// The file's attachments couldn't be read.
    #[error("failed to read attachments of {}", path.display())]
    #[diagnostic(code(rassterise::attachments))]
    Attachments {
        /// The file.
        path: PathBuf,
        /// The parser's error.
        source: matroska::Error,
    },

    /// A track's data is stored in a way this tool can't decode.
    #[error("track {track} uses {what}, which is not supported")]
    #[diagnostic(
        code(rassterise::unsupported_encoding),
        help("remux the file with mkvmerge to store the track uncompressed")
    )]
    UnsupportedEncoding {
        /// The track number.
        track: u64,
        /// The encoding, such as "bzlib compression".
        what: &'static str,
    },

    /// A compressed block or header couldn't be decompressed.
    #[error("failed to decompress data of track {track}")]
    #[diagnostic(code(rassterise::decompress))]
    Decompress {
        /// The track number.
        track: u64,
        /// The decompressor's error.
        source: std::io::Error,
    },

    /// libass couldn't allocate one of its objects.
    #[error("libass failed to create a {what}")]
    #[diagnostic(code(rassterise::libass_init))]
    LibassInit {
        /// The object: "library", "renderer" or "track".
        what: &'static str,
    },

    /// The input has no video track to take the canvas size from.
    #[error("{} has no video track", path.display())]
    #[diagnostic(
        code(rassterise::no_video),
        help("subtitles are drawn at the video's resolution and frame rate")
    )]
    NoVideo {
        /// The file.
        path: PathBuf,
    },

    /// The video is too large for a PGS stream.
    #[error("the video is {width}×{height}, larger than PGS supports")]
    #[diagnostic(code(rassterise::video_size))]
    VideoSize {
        /// Width in pixels.
        width: u32,
        /// Height in pixels.
        height: u32,
    },

    /// A frame rate that isn't a positive number.
    #[error("{fps} is not a valid frame rate")]
    #[diagnostic(code(rassterise::fps))]
    Fps {
        /// The rate given.
        fps: f64,
    },

    /// An output file exists and overwriting wasn't allowed.
    #[error("{} already exists", path.display())]
    #[diagnostic(
        code(rassterise::output_exists),
        help("remove it, or allow overwriting (--force)")
    )]
    OutputExists {
        /// The file.
        path: PathBuf,
    },

    /// Encoding or writing a track's PGS stream failed.
    #[error("failed to encode track {track} as PGS")]
    #[diagnostic(code(rassterise::encode))]
    Encode {
        /// The track number.
        track: u64,
        /// The encoder's error.
        #[diagnostic_source]
        source: pgs_encoder::Error,
    },

    /// An output file couldn't be created or written.
    #[error("failed to write {}", path.display())]
    #[diagnostic(code(rassterise::write))]
    Write {
        /// The file.
        path: PathBuf,
        /// Why it failed.
        source: std::io::Error,
    },

    /// A directory to write into already has files in it.
    #[error("{} is not empty", path.display())]
    #[diagnostic(
        code(rassterise::output_not_empty),
        help("choose another directory, or write into it anyway (--force)")
    )]
    OutputNotEmpty {
        /// The directory.
        path: PathBuf,
    },

    /// A PNG file couldn't be written.
    #[error("failed to write {}", path.display())]
    #[diagnostic(code(rassterise::png))]
    Png {
        /// The file.
        path: PathBuf,
        /// The encoder's error.
        source: png::EncodingError,
    },

    /// The work was stopped on request, such as by Ctrl-C.
    #[error("cancelled")]
    #[diagnostic(code(rassterise::cancelled))]
    Cancelled,

    /// The output would replace the input.
    #[error("the output {} is the input file", path.display())]
    #[diagnostic(code(rassterise::output_is_input))]
    OutputIsInput {
        /// The file.
        path: PathBuf,
    },

    /// mkvmerge isn't installed.
    #[error("mkvmerge was not found")]
    #[diagnostic(
        code(rassterise::mkvmerge_not_found),
        help(
            "install MKVToolNix, or write sidecar files instead, which don't \
             need it"
        )
    )]
    MkvmergeNotFound,

    /// mkvmerge failed.
    #[error("mkvmerge failed: {message}")]
    #[diagnostic(code(rassterise::mkvmerge))]
    Mkvmerge {
        /// What mkvmerge reported.
        message: String,
    },

    /// mkvmerge's track list couldn't be read.
    #[error("failed to read mkvmerge's track list")]
    #[diagnostic(code(rassterise::mkvmerge_output))]
    MkvmergeOutput {
        /// The parser's error.
        source: serde_json::Error,
    },

    /// mkvmerge doesn't list a track found when probing the file.
    #[error("mkvmerge does not list track {track}")]
    #[diagnostic(code(rassterise::track_not_found))]
    TrackNotFound {
        /// The track number.
        track: u64,
    },

    /// Data passed to libass was larger than its `int` size parameters
    /// allow.
    #[error("{what} is {len} bytes, more than libass accepts")]
    #[diagnostic(code(rassterise::libass_input_too_large))]
    LibassInputTooLarge {
        /// What the data was, such as "font".
        what: &'static str,
        /// Its length in bytes.
        len: usize,
    },
}
