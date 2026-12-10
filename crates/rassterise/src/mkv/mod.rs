//! Reading Matroska files: track information, ASS subtitle blocks and font
//! attachments. Writing them is left to mkvmerge.

mod attachments;
mod demux;
mod mux;

pub use attachments::{Font, read_fonts};
pub use demux::{
    AssTrackInfo, MkvInfo, SubtitleBlock, VideoInfo, probe, read_blocks,
};
pub use mux::{MuxTrack, default_mux_output, mux};
