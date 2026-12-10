use std::{
    collections::HashMap,
    fs::File,
    io::{BufReader, Read},
    path::Path,
    time::Duration,
};

use flate2::read::ZlibDecoder;
use matroska_demuxer::{
    ContentCompAlgo, ContentEncodingValue, Frame, MatroskaFile, TrackEntry,
    TrackType,
};

use crate::{Error, Result};

/// Codec IDs of SSA/ASS subtitle tracks, current and legacy.
const ASS_CODECS: [&str; 4] = ["S_TEXT/ASS", "S_TEXT/SSA", "S_ASS", "S_SSA"];

/// The Matroska default for a track without a language element.
const DEFAULT_LANGUAGE: &str = "eng";

/// What a Matroska file contains, as far as subtitle conversion cares.
#[derive(Clone, Debug, PartialEq)]
pub struct MkvInfo {
    /// The first video track, if there is one.
    pub video: Option<VideoInfo>,
    /// The SSA/ASS subtitle tracks, in file order.
    pub ass_tracks: Vec<AssTrackInfo>,
}

/// The properties of a video track that subtitles are rendered for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoInfo {
    /// Width of the stored frames, in pixels.
    pub width: u32,
    /// Height of the stored frames, in pixels.
    pub height: u32,
    /// Display width, in the file's display unit, if it differs from
    /// `width`.
    pub display_width: Option<u64>,
    /// Display height, in the file's display unit, if it differs from
    /// `height`.
    pub display_height: Option<u64>,
    /// How long each frame lasts, if the file says.
    pub frame_duration: Option<Duration>,
}

impl VideoInfo {
    /// Frames per second, if the file gives a frame duration.
    #[must_use]
    pub fn fps(&self) -> Option<f64> {
        self.frame_duration.map(|d| 1.0 / d.as_secs_f64())
    }

    /// The width of a pixel relative to its height: above 1 for
    /// anamorphic video that is stretched horizontally when shown.
    #[must_use]
    #[expect(clippy::cast_precision_loss, reason = "sizes are far below 2^52")]
    pub fn pixel_aspect_ratio(&self) -> f64 {
        let (Some(dw), Some(dh)) = (self.display_width, self.display_height)
        else {
            return 1.0;
        };
        let display = dw as f64 / dh as f64;
        let storage = f64::from(self.width) / f64::from(self.height);
        display / storage
    }
}

/// An SSA/ASS subtitle track.
#[derive(Clone, Debug, PartialEq)]
pub struct AssTrackInfo {
    /// The Matroska track number, as stored in blocks. Not the same as
    /// mkvmerge's 0-based track IDs.
    pub number: u64,
    /// The track's unique ID.
    pub uid: u64,
    /// The ISO 639-2 language code; `eng` when the file doesn't say, as
    /// Matroska specifies.
    pub language: String,
    /// The BCP 47 language tag, if the file has one. It takes precedence
    /// over `language`.
    pub language_bcp47: Option<String>,
    /// The track's name.
    pub name: Option<String>,
    /// Whether the track is flagged as default.
    pub default: bool,
    /// Whether the track is flagged as forced.
    pub forced: bool,
    codec_private: Vec<u8>,
    encodings: Vec<Encoding>,
}

impl AssTrackInfo {
    /// A track with no header or encodings, for tests elsewhere in the
    /// crate.
    #[cfg(test)]
    pub(crate) fn for_test(
        number: u64,
        language: &str,
        language_bcp47: Option<&str>,
        name: Option<&str>,
        default: bool,
        forced: bool,
    ) -> Self {
        Self {
            number,
            uid: number,
            language: language.to_owned(),
            language_bcp47: language_bcp47.map(str::to_owned),
            name: name.map(str::to_owned),
            default,
            forced,
            codec_private: Vec::new(),
            encodings: Vec::new(),
        }
    }

    /// The script header (CodecPrivate): everything in the ASS file before
    /// the events.
    ///
    /// # Errors
    ///
    /// [`Error::UnsupportedEncoding`] or [`Error::Decompress`] if the header
    /// is stored in a way that can't be decoded.
    pub fn header(&self) -> Result<Vec<u8>> {
        self.decode(self.codec_private.clone(), Scope::CodecPrivate)
    }

    /// Undo the track's content encodings on `data`.
    fn decode(&self, mut data: Vec<u8>, scope: Scope) -> Result<Vec<u8>> {
        // Encodings are applied in ascending order, so undo them in reverse.
        for encoding in self.encodings.iter().rev() {
            if encoding.scope & scope as u64 == 0 {
                continue;
            }
            data = match &encoding.kind {
                EncodingKind::Zlib => {
                    let mut out = Vec::with_capacity(data.len() * 4);
                    ZlibDecoder::new(data.as_slice())
                        .read_to_end(&mut out)
                        .map_err(|source| Error::Decompress {
                            track: self.number,
                            source,
                        })?;
                    out
                },
                EncodingKind::StrippedHeader(prefix) => {
                    let mut out = prefix.clone();
                    out.extend_from_slice(&data);
                    out
                },
                &EncodingKind::Unsupported(what) => {
                    return Err(Error::UnsupportedEncoding {
                        track: self.number,
                        what,
                    });
                },
            };
        }
        Ok(data)
    }
}

/// The parts of a track a content encoding applies to.
#[derive(Clone, Copy)]
#[repr(u64)]
enum Scope {
    Frames = 1,
    CodecPrivate = 2,
}

/// A content encoding, as far as decoding needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Encoding {
    scope: u64,
    kind: EncodingKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum EncodingKind {
    Zlib,
    /// Header stripping: every frame had these bytes removed from its start.
    StrippedHeader(Vec<u8>),
    Unsupported(&'static str),
}

impl Encoding {
    fn from_entry(encoding: &matroska_demuxer::ContentEncoding) -> Self {
        let kind = match encoding.encoding() {
            ContentEncodingValue::Compression(compression) => {
                match compression.algo() {
                    ContentCompAlgo::Zlib => EncodingKind::Zlib,
                    ContentCompAlgo::Stripping => EncodingKind::StrippedHeader(
                        compression.settings().unwrap_or_default().to_vec(),
                    ),
                    ContentCompAlgo::Bzlib => {
                        EncodingKind::Unsupported("bzlib compression")
                    },
                    ContentCompAlgo::Lzo1x => {
                        EncodingKind::Unsupported("LZO compression")
                    },
                    ContentCompAlgo::Unknown => {
                        EncodingKind::Unsupported("an unknown compression")
                    },
                }
            },
            ContentEncodingValue::Encryption(_) => {
                EncodingKind::Unsupported("encryption")
            },
            ContentEncodingValue::Unknown => {
                EncodingKind::Unsupported("an unknown content encoding")
            },
        };
        Self {
            scope: encoding.scope(),
            kind,
        }
    }
}

/// One subtitle block: an ASS event line without its timing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubtitleBlock {
    /// Start time in milliseconds.
    pub start_ms: i64,
    /// Duration in milliseconds. ASS blocks always have one in practice.
    pub duration_ms: Option<i64>,
    /// `ReadOrder, Layer, Style, Name, MarginL, MarginR, MarginV, Effect,
    /// Text`, as Matroska stores ASS events.
    pub data: Vec<u8>,
}

fn open(path: &Path) -> Result<MatroskaFile<BufReader<File>>> {
    let file = File::open(path).map_err(|source| Error::Open {
        path: path.to_owned(),
        source,
    })?;
    MatroskaFile::open(BufReader::new(file)).map_err(|source| Error::Demux {
        path: path.to_owned(),
        source,
    })
}

/// Read the video and ASS track information of the Matroska file at
/// `path`.
///
/// # Errors
///
/// [`Error::Open`] or [`Error::Demux`] if the file can't be read.
pub fn probe(path: &Path) -> Result<MkvInfo> {
    let file = open(path)?;
    let tracks = file.tracks();
    let video = tracks
        .iter()
        .find(|t| t.track_type() == TrackType::Video)
        .and_then(video_info);
    let ass_tracks = tracks
        .iter()
        .filter(|t| ASS_CODECS.contains(&t.codec_id()))
        .map(ass_track_info)
        .collect();
    Ok(MkvInfo { video, ass_tracks })
}

fn video_info(track: &TrackEntry) -> Option<VideoInfo> {
    let video = track.video()?;
    let width = u32::try_from(video.pixel_width().get()).ok()?;
    let height = u32::try_from(video.pixel_height().get()).ok()?;
    Some(VideoInfo {
        width,
        height,
        display_width: video.display_width().map(|w| w.get()),
        display_height: video.display_height().map(|h| h.get()),
        frame_duration: track
            .default_duration()
            .map(|ns| Duration::from_nanos(ns.get())),
    })
}

fn ass_track_info(track: &TrackEntry) -> AssTrackInfo {
    let mut encodings: Vec<_> = track
        .content_encodings()
        .unwrap_or_default()
        .iter()
        .map(|e| (e.order(), Encoding::from_entry(e)))
        .collect();
    encodings.sort_by_key(|&(order, _)| order);

    AssTrackInfo {
        number: track.track_number().get(),
        uid: track.track_uid().get(),
        language: track.language().unwrap_or(DEFAULT_LANGUAGE).to_owned(),
        language_bcp47: track.language_bcp47().map(str::to_owned),
        name: track.name().map(str::to_owned),
        default: track.flag_default(),
        forced: track.flag_forced(),
        codec_private: track.codec_private().unwrap_or_default().to_vec(),
        encodings: encodings.into_iter().map(|(_, e)| e).collect(),
    }
}

/// Read every block of the given ASS tracks from the Matroska file at
/// `path`, in one pass over the file. The result maps each track number to
/// its blocks in file order.
///
/// # Errors
///
/// [`Error::Open`] or [`Error::Demux`] if the file can't be read, or a
/// decoding error if a block can't be decompressed.
pub fn read_blocks(
    path: &Path,
    tracks: &[&AssTrackInfo],
) -> Result<HashMap<u64, Vec<SubtitleBlock>>> {
    let mut file = open(path)?;
    let scale = file.info().timestamp_scale().get();
    let to_ms = |ticks: u64| -> i64 {
        let ns = u128::from(ticks) * u128::from(scale);
        i64::try_from((ns + 500_000) / 1_000_000).unwrap_or(i64::MAX)
    };

    let wanted: HashMap<u64, &AssTrackInfo> =
        tracks.iter().map(|t| (t.number, *t)).collect();
    let mut blocks: HashMap<u64, Vec<SubtitleBlock>> =
        wanted.keys().map(|&number| (number, Vec::new())).collect();

    let mut frame = Frame::default();
    while file.next_frame(&mut frame).map_err(|source| Error::Demux {
        path: path.to_owned(),
        source,
    })? {
        let Some(track) = wanted.get(&frame.track) else {
            continue;
        };
        let data =
            track.decode(std::mem::take(&mut frame.data), Scope::Frames)?;
        blocks
            .get_mut(&frame.track)
            .expect("every wanted track has a block list")
            .push(SubtitleBlock {
                start_ms: to_ms(frame.timestamp),
                duration_ms: frame.duration.map(to_ms),
                data,
            });
    }
    Ok(blocks)
}

#[cfg(test)]
mod tests {
    use std::{io::Write, process::Command};

    use flate2::{Compression, write::ZlibEncoder};

    use super::*;
    use crate::mkv::read_fonts;

    fn track(encodings: Vec<Encoding>) -> AssTrackInfo {
        AssTrackInfo {
            number: 1,
            uid: 1,
            language: "eng".into(),
            language_bcp47: None,
            name: None,
            default: false,
            forced: false,
            codec_private: Vec::new(),
            encodings,
        }
    }

    fn zlib(data: &[u8]) -> Vec<u8> {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn decodes_encodings_in_reverse_order() {
        // Stripped first (order 0), then compressed (order 1).
        let track = track(vec![
            Encoding {
                scope: 1,
                kind: EncodingKind::StrippedHeader(b"0,0,".to_vec()),
            },
            Encoding {
                scope: 3,
                kind: EncodingKind::Zlib,
            },
        ]);
        let stored = zlib(b"Default,,0,0,0,,Hi");
        assert_eq!(
            track.decode(stored.clone(), Scope::Frames).unwrap(),
            b"0,0,Default,,0,0,0,,Hi"
        );
        // Only the zlib encoding covers the codec private data.
        assert_eq!(
            track.decode(stored, Scope::CodecPrivate).unwrap(),
            b"Default,,0,0,0,,Hi"
        );
    }

    #[test]
    fn unsupported_encodings_are_errors() {
        let track = track(vec![Encoding {
            scope: 1,
            kind: EncodingKind::Unsupported("bzlib compression"),
        }]);
        assert!(matches!(
            track.decode(vec![1, 2, 3], Scope::Frames),
            Err(Error::UnsupportedEncoding { track: 1, .. })
        ));
    }

    #[test]
    fn pixel_aspect_ratio() {
        let mut video = VideoInfo {
            width: 720,
            height: 480,
            display_width: None,
            display_height: None,
            frame_duration: Some(Duration::from_nanos(41_708_333)),
        };
        assert!((video.pixel_aspect_ratio() - 1.0).abs() < 1e-9);
        assert!((video.fps().unwrap() - 23.976).abs() < 1e-3);
        video.display_width = Some(16);
        video.display_height = Some(9);
        assert!((video.pixel_aspect_ratio() - 1.185_185).abs() < 1e-6);
    }

    const SCRIPT: &str = "\
[Script Info]
ScriptType: v4.00+
PlayResX: 1920
PlayResY: 1080

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, \
                          OutlineColour, BackColour, Bold, Italic, Underline, \
                          StrikeOut, ScaleX, ScaleY, Spacing, Angle, \
                          BorderStyle, Outline, Shadow, Alignment, MarginL, \
                          MarginR, MarginV, Encoding
Style: Default,Arial,60,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,\
                          100,100,0,0,1,2,0,2,10,10,40,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:01.00,0:00:03.50,Default,,0,0,0,,Hello
Dialogue: 1,0:00:02.00,0:00:04.00,Default,,0,0,0,,World
";

    /// Build a Matroska file with two ASS tracks and a font attachment.
    fn fixture(dir: &Path) -> std::path::PathBuf {
        let script = dir.join("subs.ass");
        std::fs::write(&script, SCRIPT).unwrap();
        let font = dir.join("Font.ttf");
        std::fs::write(&font, b"not really a font").unwrap();
        let cover = dir.join("cover.jpg");
        std::fs::write(&cover, b"not really a picture").unwrap();
        let output = dir.join("fixture.mkv");

        let status = Command::new("mkvmerge")
            .arg("--quiet")
            .arg("--output")
            .arg(&output)
            // Track 1: zlib compressed, which older mkvmerge versions did by
            // default.
            .args(["--compression", "0:zlib"])
            .args(["--language", "0:en-GB", "--track-name", "0:Dialogue"])
            .args(["--forced-display-flag", "0:1"])
            .arg(&script)
            // Track 2: uncompressed, Japanese.
            .args(["--language", "0:ja", "--compression", "0:none"])
            .args(["--default-track-flag", "0:0"])
            .arg(&script)
            .args(["--attachment-mime-type", "font/ttf", "--attach-file"])
            .arg(&font)
            .args(["--attachment-mime-type", "image/jpeg", "--attach-file"])
            .arg(&cover)
            .status()
            .expect("mkvmerge should be installed to run this test");
        assert!(status.success(), "mkvmerge failed");
        output
    }

    #[test]
    #[ignore = "needs mkvmerge; run with --include-ignored"]
    fn reads_mkvmerge_output() {
        let dir = tempfile::tempdir().unwrap();
        let path = fixture(dir.path());

        let info = probe(&path).unwrap();
        assert_eq!(info.video, None);
        let [english, japanese] = info.ass_tracks.as_slice() else {
            panic!("expected two ASS tracks, got {:?}", info.ass_tracks);
        };
        assert_eq!(english.language, "eng");
        assert_eq!(english.language_bcp47.as_deref(), Some("en-GB"));
        assert_eq!(english.name.as_deref(), Some("Dialogue"));
        assert!(english.forced);
        assert_eq!(english.encodings, [Encoding {
            scope: 1,
            kind: EncodingKind::Zlib,
        }]);
        assert_eq!(japanese.language, "jpn");
        assert!(!japanese.default);
        assert!(japanese.encodings.is_empty());

        for track in [english, japanese] {
            let header = String::from_utf8(track.header().unwrap()).unwrap();
            assert!(header.starts_with("[Script Info]"));
            assert!(header.contains("Style: Default,Arial,60"));
        }

        let blocks = read_blocks(&path, &[english, japanese]).unwrap();
        for track in [english, japanese] {
            let blocks = &blocks[&track.number];
            assert_eq!(blocks.len(), 2);
            assert_eq!(
                (blocks[0].start_ms, blocks[0].duration_ms),
                (1000, Some(2500))
            );
            assert_eq!(
                (blocks[1].start_ms, blocks[1].duration_ms),
                (2000, Some(2000))
            );
            assert_eq!(blocks[0].data, b"0,0,Default,,0,0,0,,Hello");
            assert_eq!(blocks[1].data, b"1,1,Default,,0,0,0,,World");
        }

        let fonts = read_fonts(&path).unwrap();
        assert_eq!(fonts, [crate::mkv::Font {
            name: "Font.ttf".into(),
            data: b"not really a font".to_vec(),
        }]);
    }
}
