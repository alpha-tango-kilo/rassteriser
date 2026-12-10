//! Converting ASS tracks of a Matroska file to PGS.

use std::{
    io::{BufWriter, Write},
    panic,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use pgs_encoder::{
    ColorMatrix, Encoder, EncoderConfig, FrameRate, QuantizeOptions,
};
use tempfile::NamedTempFile;

use crate::{
    Error, Result,
    mkv::{
        AssTrackInfo, Font, MkvInfo, SubtitleBlock, VideoInfo, read_blocks,
        read_fonts,
    },
    render::{Library, Renderer, RendererConfig, Track},
    sidecar::sidecar_paths,
    timeline::Timeline,
};

/// Where converted tracks go.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum OutputMode {
    /// A `.sup` file per track next to the input, named by
    /// [`sidecar_paths`].
    #[default]
    Sidecar,
}

/// How to convert.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConvertOptions {
    /// Where the PGS tracks go.
    pub mode: OutputMode,
    /// Replace output files that already exist.
    pub overwrite: bool,
    /// The video frame rate, overriding the file's.
    pub fps: Option<f64>,
    /// How pictures are reduced to a palette.
    pub quantize: QuantizeOptions,
}

/// Receives progress while tracks are converted, from several threads at
/// once. Every method does nothing by default, and `()` ignores progress.
pub trait Progress: Sync {
    /// Rendering of `track` has started; its last event ends at `end_ms`.
    fn start(&self, _track: &AssTrackInfo, _end_ms: u64) {}

    /// `track` has been rendered up to `position_ms`.
    fn advance(&self, _track: &AssTrackInfo, _position_ms: u64) {}

    /// `track` has been encoded.
    fn finish(&self, _track: &AssTrackInfo) {}
}

impl Progress for () {}

/// The canvas and frame grid subtitles are rendered on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoFormat {
    /// Width in pixels.
    pub width: u16,
    /// Height in pixels.
    pub height: u16,
    /// How long each frame lasts.
    pub frame_duration: Duration,
}

impl VideoFormat {
    /// 23.976 fps, used when the file doesn't give a frame rate.
    pub const FALLBACK_FRAME_DURATION: Duration =
        Duration::from_nanos(1_001_000_000 / 24);

    /// The format of `video`. `fps` overrides its frame rate; without
    /// either, 23.976 fps is assumed with a warning.
    ///
    /// # Errors
    ///
    /// - [`Error::VideoSize`] if the video is wider or taller than 65535.
    /// - [`Error::Fps`] if `fps` isn't a positive number.
    pub fn new(video: &VideoInfo, fps: Option<f64>) -> Result<Self> {
        let size_error = || Error::VideoSize {
            width: video.width,
            height: video.height,
        };
        let frame_duration = match (fps, video.frame_duration) {
            (Some(fps), _) => Duration::try_from_secs_f64(fps.recip())
                .ok()
                .filter(|duration| fps > 0.0 && !duration.is_zero())
                .ok_or(Error::Fps { fps })?,
            (None, Some(duration)) if !duration.is_zero() => duration,
            (None, _) => {
                log::warn!(
                    "the video doesn't give a frame rate; assuming 23.976 fps"
                );
                Self::FALLBACK_FRAME_DURATION
            },
        };
        Ok(Self {
            width: u16::try_from(video.width).map_err(|_| size_error())?,
            height: u16::try_from(video.height).map_err(|_| size_error())?,
            frame_duration,
        })
    }

    /// The PGS frame rate code closest to the frame duration.
    #[must_use]
    pub fn frame_rate(&self) -> FrameRate {
        FrameRate::nearest(self.frame_duration.as_secs_f64().recip())
    }
}

/// Convert `tracks` of the Matroska file at `input`, described by `info`,
/// and return the files written, in the order of `tracks`.
///
/// Tracks are rendered in parallel, one thread each. Output is written to
/// temporary files that are moved into place only once every track has
/// succeeded.
///
/// # Errors
///
/// - [`Error::NoVideo`] if the file has no video track.
/// - [`Error::OutputExists`] if an output exists and
///   [`ConvertOptions::overwrite`] is off.
/// - Errors from reading the file, encoding or writing.
pub fn convert(
    input: &Path,
    info: &MkvInfo,
    tracks: &[&AssTrackInfo],
    options: &ConvertOptions,
    progress: &dyn Progress,
) -> Result<Vec<PathBuf>> {
    let video = info.video.as_ref().ok_or_else(|| Error::NoVideo {
        path: input.to_owned(),
    })?;
    let format = VideoFormat::new(video, options.fps)?;
    let outputs = match options.mode {
        OutputMode::Sidecar => sidecar_paths(input, tracks),
    };
    if !options.overwrite
        && let Some(path) = outputs.iter().find(|path| path.exists())
    {
        return Err(Error::OutputExists { path: path.clone() });
    }

    let headers = tracks
        .iter()
        .map(|track| track.header())
        .collect::<Result<Vec<_>>>()?;
    let mut blocks = read_blocks(input, tracks)?;
    let fonts = read_fonts(input)?;
    log::debug!("{} fonts attached", fonts.len());

    let encoded = thread::scope(|scope| {
        let handles = tracks
            .iter()
            .zip(&headers)
            .zip(&outputs)
            .map(|((&track, header), output)| {
                let blocks = blocks.remove(&track.number).unwrap_or_default();
                let fonts = &fonts;
                scope.spawn(move || {
                    let file = temporary_file(output)?;
                    let input = TrackInput {
                        track,
                        header,
                        blocks: &blocks,
                        fonts,
                    };
                    let writer = encode_track(
                        &input,
                        &format,
                        options.quantize,
                        BufWriter::new(file),
                        progress,
                    )?;
                    writer.into_inner().map_err(|error| Error::Write {
                        path: output.clone(),
                        source: error.into_error(),
                    })
                })
            })
            .collect::<Vec<_>>();
        handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|payload| panic::resume_unwind(payload))
            })
            .collect::<Result<Vec<_>>>()
    })?;

    for (file, output) in encoded.into_iter().zip(&outputs) {
        let persisted = if options.overwrite {
            file.persist(output)
        } else {
            file.persist_noclobber(output)
        };
        persisted.map_err(|error| match error.error.kind() {
            std::io::ErrorKind::AlreadyExists => Error::OutputExists {
                path: output.clone(),
            },
            _ => Error::Write {
                path: output.clone(),
                source: error.error,
            },
        })?;
    }
    Ok(outputs)
}

/// Everything read from the file for one track.
#[derive(Clone, Copy, Debug)]
pub struct TrackInput<'a> {
    /// The track.
    pub track: &'a AssTrackInfo,
    /// Its decoded script header.
    pub header: &'a [u8],
    /// Its decoded blocks.
    pub blocks: &'a [SubtitleBlock],
    /// The file's attached fonts.
    pub fonts: &'a [Font],
}

/// Render one track and write it to `out` as a PGS stream.
///
/// The palette uses the matrix named by the script's `YCbCr Matrix` header,
/// as VSFilter did, or else the one that matches the video's height.
///
/// # Errors
///
/// libass errors, or [`Error::Encode`] if encoding or writing fails.
pub fn encode_track<W: Write>(
    input: &TrackInput<'_>,
    format: &VideoFormat,
    quantize: QuantizeOptions,
    out: W,
    progress: &dyn Progress,
) -> Result<W> {
    let number = input.track.number;
    let mut library = Library::new()?;
    for font in input.fonts {
        library.add_font(&font.name, &font.data)?;
    }
    let mut track = Track::new(&library)?;
    track.process_codec_private(input.header)?;
    let mut end_ms = 0;
    let mut untimed = 0;
    for block in input.blocks {
        let Some(duration_ms) = block.duration_ms else {
            untimed += 1;
            continue;
        };
        track.process_chunk(&block.data, block.start_ms, duration_ms)?;
        let end = block.start_ms.saturating_add(duration_ms);
        end_ms = end_ms.max(u64::try_from(end).unwrap_or(0));
    }
    if untimed > 0 {
        log::warn!(
            "track {number}: skipped {untimed} blocks without a duration"
        );
    }

    let (width, height) = (format.width, format.height);
    let color_matrix = track
        .color_matrix()
        .unwrap_or_else(|| ColorMatrix::for_height(usize::from(height)));
    log::debug!("track {number}: palette matrix {color_matrix:?}");
    let mut renderer =
        Renderer::new(&library, &RendererConfig::new(width, height))?;
    let mut encoder = Encoder::new(
        EncoderConfig {
            width,
            height,
            frame_rate: format.frame_rate(),
            color_matrix,
            quantize,
        },
        out,
    );

    progress.start(input.track, end_ms);
    let timeline = Timeline::new(
        &mut renderer,
        &mut track,
        usize::from(width),
        usize::from(height),
        format.frame_duration,
        None,
    );
    let encode_error = |source| Error::Encode {
        track: number,
        source,
    };
    for raster in timeline {
        encoder
            .push(raster.pts(), raster.image.as_ref())
            .map_err(encode_error)?;
        progress.advance(input.track, raster.time_ms);
    }
    let out = encoder.finish().map_err(encode_error)?;
    progress.finish(input.track);
    Ok(out)
}

/// A temporary file in the directory `output` will be moved to.
fn temporary_file(output: &Path) -> Result<NamedTempFile> {
    let directory = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    tempfile::Builder::new()
        .prefix(".ass2pgs-")
        .suffix(".tmp")
        .tempfile_in(directory)
        .map_err(|source| Error::Write {
            path: output.to_owned(),
            source,
        })
}

#[cfg(test)]
mod tests {
    use std::{fs, process::Command};

    use super::*;
    use crate::mkv::probe;

    const SCRIPT: &str = "[Script Info]
ScriptType: v4.00+
PlayResX: 320
PlayResY: 180

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, \
                          OutlineColour, BackColour, Bold, Italic, Underline, \
                          StrikeOut, ScaleX, ScaleY, Spacing, Angle, \
                          BorderStyle, Outline, Shadow, Alignment, MarginL, \
                          MarginR, MarginV, Encoding
Style: Default,sans-serif,20,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,\
                          0,100,100,0,0,1,1,0,2,10,10,10,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,Hello
Dialogue: 0,0:00:02.00,0:00:03.00,Default,,0,0,0,,World
";

    /// A 4 s, 320×180, 25 fps video with two ASS tracks: English, named
    /// and forced, then Japanese.
    fn fixture(dir: &Path) -> PathBuf {
        let script = dir.join("script.ass");
        fs::write(&script, SCRIPT).unwrap();
        let output = dir.join("Show - 01.mkv");
        let status = Command::new("ffmpeg")
            .args(["-loglevel", "error", "-f", "lavfi", "-i"])
            .arg("color=c=black:s=320x180:r=25:d=4")
            .arg("-i")
            .arg(&script)
            .arg("-i")
            .arg(&script)
            .args(["-map", "0", "-map", "1", "-map", "2", "-c:v", "ffv1"])
            .args(["-c:s", "copy", "-metadata:s:s:0", "language=eng"])
            .args(["-metadata:s:s:0", "title=Signs & Songs"])
            .args(["-disposition:s:0", "forced", "-disposition:s:1", "0"])
            .args(["-metadata:s:s:1", "language=jpn"])
            .arg(&output)
            .status()
            .expect("ffmpeg should be installed to run this test");
        assert!(status.success(), "ffmpeg failed");
        output
    }

    /// The (PTS, segment type) of every segment in a PGS stream.
    fn segments(mut data: &[u8]) -> Vec<(u32, u8)> {
        let mut segments = Vec::new();
        while !data.is_empty() {
            assert_eq!(&data[..2], b"PG");
            let pts = u32::from_be_bytes(data[2..6].try_into().unwrap());
            let size = usize::from(u16::from_be_bytes([data[11], data[12]]));
            segments.push((pts, data[10]));
            data = &data[13 + size..];
        }
        segments
    }

    #[test]
    #[ignore = "needs ffmpeg; run with --include-ignored"]
    fn writes_sidecars() {
        let dir = tempfile::tempdir().unwrap();
        let input = fixture(dir.path());
        let info = probe(&input).unwrap();
        let video = info.video.as_ref().unwrap();
        let format = VideoFormat::new(video, None).unwrap();
        assert_eq!(format.frame_duration, Duration::from_millis(40));
        let tracks = info.ass_tracks.iter().collect::<Vec<_>>();
        let options = ConvertOptions::default();

        let outputs = convert(&input, &info, &tracks, &options, &()).unwrap();
        let names = outputs
            .iter()
            .map(|path| path.file_name().unwrap().to_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(names, [
            "Show - 01.eng.signs-songs.forced.sup",
            "Show - 01.jpn.sup"
        ]);

        for output in &outputs {
            // Show at 1 s, change at 2 s, clear at 3 s: each display set
            // ends with an END segment.
            let ends = segments(&fs::read(output).unwrap())
                .into_iter()
                .filter(|&(_, kind)| kind == 0x80)
                .map(|(pts, _)| pts)
                .collect::<Vec<_>>();
            assert_eq!(ends, [90_000, 180_000, 270_000]);
        }
        // No temporary files are left behind.
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 4);

        let error = convert(&input, &info, &tracks, &options, &()).unwrap_err();
        assert!(matches!(error, Error::OutputExists { .. }), "{error:?}");
        let overwrite = ConvertOptions {
            overwrite: true,
            ..options
        };
        convert(&input, &info, &tracks, &overwrite, &()).unwrap();
    }

    #[test]
    fn video_format() {
        let video = VideoInfo {
            width: 1920,
            height: 1080,
            display_width: None,
            display_height: None,
            frame_duration: None,
        };
        let format = VideoFormat::new(&video, None).unwrap();
        assert_eq!(format.frame_duration, VideoFormat::FALLBACK_FRAME_DURATION);
        assert_eq!(format.frame_rate(), FrameRate::Fps23_976);
        let format = VideoFormat::new(&video, Some(50.0)).unwrap();
        assert_eq!(format.frame_duration, Duration::from_millis(20));
        for fps in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(matches!(
                VideoFormat::new(&video, Some(fps)),
                Err(Error::Fps { .. })
            ));
        }
        let huge = VideoInfo {
            width: 70_000,
            ..video
        };
        assert!(matches!(
            VideoFormat::new(&huge, None),
            Err(Error::VideoSize { .. })
        ));
    }
}
