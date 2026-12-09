//! Reading Matroska files: track information, ASS subtitle blocks and font
//! attachments.

mod attachments;
mod demux;

pub use attachments::{Font, read_fonts};
pub use demux::{
    AssTrackInfo, MkvInfo, SubtitleBlock, VideoInfo, probe, read_blocks,
};
