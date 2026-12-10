//! Converting ASS tracks of a Matroska file to PGS.

use std::{
    collections::{BTreeSet, HashMap},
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
    Error, Result, fonts,
    mkv::{
        AssTrackInfo, Font, MkvInfo, MuxTrack, SubtitleBlock, VideoInfo, mux,
        read_blocks, read_fonts,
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
    /// A copy of the input at `output`, with the PGS tracks added after its
    /// tracks, in the order of their ASS sources. Needs mkvmerge.
    Add {
        /// The new Matroska file, such as
        /// [`default_mux_output`](crate::mkv::default_mux_output).
        output: PathBuf,
    },
    /// Like [`Add`](Self::Add), but without the converted ASS tracks, and
    /// without the attached fonts that only they used.
    Replace {
        /// The new Matroska file.
        output: PathBuf,
    },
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
/// once, and can ask for the work to stop. Every method does nothing by
/// default, and `()` ignores progress.
pub trait Progress: Sync {
    /// Rendering of `track` has started; its last event ends at `end_ms`.
    fn start(&self, _track: &AssTrackInfo, _end_ms: u64) {}

    /// `track` has been rendered up to `position_ms`.
    fn advance(&self, _track: &AssTrackInfo, _position_ms: u64) {}

    /// `track` has been encoded.
    fn finish(&self, _track: &AssTrackInfo) {}

    /// Whether to stop as soon as possible, failing with
    /// [`Error::Cancelled`]. Checked after each picture.
    fn is_cancelled(&self) -> bool {
        false
    }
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
/// and return the files written: one sidecar per track, in the order of
/// `tracks`, or the one muxed file.
///
/// Tracks are rendered in parallel, one thread each. Output is written to
/// temporary files next to its destination, and moved into place only once
/// everything has succeeded. The input is never modified.
///
/// # Errors
///
/// - [`Error::NoVideo`] if the file has no video track.
/// - [`Error::OutputIsInput`] if the muxed output is the input file.
/// - [`Error::OutputExists`] if an output exists and
///   [`ConvertOptions::overwrite`] is off.
/// - [`Error::Cancelled`] if `progress` asks to stop. Nothing is left behind.
/// - Errors from reading the file, encoding, muxing or writing.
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
    let outputs = match &options.mode {
        OutputMode::Sidecar => sidecar_paths(input, tracks),
        OutputMode::Add { output } | OutputMode::Replace { output } => {
            if output.exists() && same_file(input, output) {
                return Err(Error::OutputIsInput {
                    path: output.clone(),
                });
            }
            vec![output.clone()]
        },
    };
    // Where each track's stream is written to first.
    let staging = match &options.mode {
        OutputMode::Sidecar => outputs.iter().collect::<Vec<_>>(),
        _ => vec![&outputs[0]; tracks.len()],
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
    // The ASS tracks a replaced file keeps, read to see which fonts they
    // use.
    let kept = match options.mode {
        OutputMode::Replace { .. } => info
            .ass_tracks
            .iter()
            .filter(|kept| tracks.iter().all(|track| track.uid != kept.uid))
            .collect(),
        _ => Vec::new(),
    };
    let mut blocks = read_blocks(input, &[tracks, &kept].concat())?;
    let fonts = read_fonts(input)?;
    log::debug!("{} fonts attached", fonts.len());
    let unused_fonts = match options.mode {
        OutputMode::Replace { .. } => unused_fonts(&kept, &blocks, &fonts)?,
        _ => Vec::new(),
    };

    let encoded = thread::scope(|scope| {
        let handles = tracks
            .iter()
            .zip(&headers)
            .zip(staging)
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
                        path: output.to_owned(),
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

    let remove_sources = match &options.mode {
        OutputMode::Sidecar => {
            for (file, output) in encoded.into_iter().zip(&outputs) {
                persist(file, output, options.overwrite)?;
            }
            return Ok(outputs);
        },
        OutputMode::Add { .. } => false,
        OutputMode::Replace { .. } => true,
    };
    let output = &outputs[0];
    let muxed = temporary_file(output)?;
    let streams = tracks
        .iter()
        .zip(&encoded)
        .map(|(&source, file)| MuxTrack {
            source,
            sup: file.path(),
        })
        .collect::<Vec<_>>();
    for font in &unused_fonts {
        log::info!("dropping unused font {}", font.name);
    }
    if !unused_fonts.is_empty() {
        let bytes = unused_fonts
            .iter()
            .map(|font| font.data.len())
            .sum::<usize>();
        log::info!(
            "dropping {} unused fonts, {:.1} MiB",
            unused_fonts.len(),
            bytes as f64 / f64::from(1 << 20)
        );
    }
    log::info!("muxing into {}", output.display());
    // A Ctrl-C reaches mkvmerge too, which then fails.
    mux(input, muxed.path(), &streams, remove_sources, &unused_fonts).map_err(
        |error| {
            if progress.is_cancelled() {
                Error::Cancelled
            } else {
                error
            }
        },
    )?;
    persist(muxed, output, options.overwrite)?;
    Ok(outputs)
}

/// The attached fonts that none of the `kept` ASS tracks uses: all of them
/// when no track is kept. See [`fonts::unused_fonts`].
fn unused_fonts<'a>(
    kept: &[&AssTrackInfo],
    blocks: &HashMap<u64, Vec<SubtitleBlock>>,
    fonts: &'a [Font],
) -> Result<Vec<&'a Font>> {
    if kept.is_empty() {
        return Ok(fonts.iter().collect());
    }
    // Parsing needs no fonts, so none are added.
    let library = Library::new()?;
    let mut used = BTreeSet::new();
    for &track in kept {
        let header = track.header()?;
        let input = TrackInput {
            track,
            header: &header,
            blocks: blocks.get(&track.number).map_or(&[], Vec::as_slice),
            fonts: &[],
        };
        let mut parsed = Track::new(&library)?;
        input.load(&mut parsed)?;
        used.extend(parsed.font_names());
    }
    log::debug!("kept tracks use fonts {used:?}");
    Ok(fonts::unused_fonts(fonts, &used))
}

/// Move a finished temporary file to `output`.
fn persist(file: NamedTempFile, output: &Path, overwrite: bool) -> Result<()> {
    let persisted = if overwrite {
        file.persist(output)
    } else {
        file.persist_noclobber(output)
    };
    persisted
        .map(drop)
        .map_err(|error| match error.error.kind() {
            std::io::ErrorKind::AlreadyExists => Error::OutputExists {
                path: output.to_owned(),
            },
            _ => Error::Write {
                path: output.to_owned(),
                source: error.error,
            },
        })
}

/// Whether two existing paths name the same file.
fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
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

impl TrackInput<'_> {
    /// A libass library with the attached fonts added.
    pub(crate) fn library(&self) -> Result<Library> {
        let mut library = Library::new()?;
        for font in self.fonts {
            library.add_font(&font.name, &font.data)?;
        }
        Ok(library)
    }

    /// Feed the header and blocks to `track`, and return when the last
    /// event ends, in milliseconds.
    pub(crate) fn load(&self, track: &mut Track<'_>) -> Result<u64> {
        track.process_codec_private(self.header)?;
        let mut end_ms = 0;
        let mut untimed = 0;
        for block in self.blocks {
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
                "track {}: skipped {untimed} blocks without a duration",
                self.track.number
            );
        }
        Ok(end_ms)
    }
}

/// Render one track and write it to `out` as a PGS stream.
///
/// The palette uses the matrix named by the script's `YCbCr Matrix` header,
/// as VSFilter did, or else the one that matches the video's height.
///
/// # Errors
///
/// libass errors, [`Error::Encode`] if encoding or writing fails, or
/// [`Error::Cancelled`] if `progress` asks to stop.
pub fn encode_track<W: Write>(
    input: &TrackInput<'_>,
    format: &VideoFormat,
    quantize: QuantizeOptions,
    out: W,
    progress: &dyn Progress,
) -> Result<W> {
    let number = input.track.number;
    let library = input.library()?;
    let mut track = Track::new(&library)?;
    let end_ms = input.load(&mut track)?;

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
        if progress.is_cancelled() {
            return Err(Error::Cancelled);
        }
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
    let mut builder = tempfile::Builder::new();
    builder.prefix(".rassterise-").suffix(".tmp");
    // Temporary files are owner-only by default, and keep that when moved
    // into place. Outputs get the usual permissions instead, narrowed by the
    // umask like any new file.
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
    builder
        .tempfile_in(directory)
        .map_err(|source| Error::Write {
            path: output.to_owned(),
            source,
        })
}

#[cfg(test)]
pub(crate) mod tests {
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
    pub(crate) fn fixture(dir: &Path) -> PathBuf {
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
        // Outputs get the same permissions as any other new file.
        #[cfg(unix)]
        {
            let reference = dir.path().join("reference");
            fs::File::create(&reference).unwrap();
            let mode = |path: &Path| fs::metadata(path).unwrap().permissions();
            for output in &outputs {
                assert_eq!(mode(output), mode(&reference), "{output:?}");
            }
            fs::remove_file(reference).unwrap();
        }

        let error = convert(&input, &info, &tracks, &options, &()).unwrap_err();
        assert!(matches!(error, Error::OutputExists { .. }), "{error:?}");
        let overwrite = ConvertOptions {
            overwrite: true,
            ..options
        };
        convert(&input, &info, &tracks, &overwrite, &()).unwrap();
    }

    /// (codec, language, name, forced) of each track `mkvmerge -J` lists.
    fn identify(path: &Path) -> Vec<(String, String, String, bool)> {
        let output = Command::new("mkvmerge").arg("-J").arg(path).output();
        let output = output.expect("mkvmerge should be installed");
        let json: serde_json::Value =
            serde_json::from_slice(&output.stdout).unwrap();
        json["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|track| {
                let properties = &track["properties"];
                let text = |key: &str| {
                    properties[key].as_str().unwrap_or_default().to_owned()
                };
                (
                    track["codec"].as_str().unwrap().to_owned(),
                    text("language"),
                    text("track_name"),
                    properties["forced_track"].as_bool().unwrap(),
                )
            })
            .collect()
    }

    #[test]
    #[ignore = "needs ffmpeg and mkvmerge; run with --include-ignored"]
    fn muxes_into_a_copy() {
        let dir = tempfile::tempdir().unwrap();
        let input = fixture(dir.path());
        let info = probe(&input).unwrap();
        let [english_ass, japanese_ass] = [0, 1].map(|i| &info.ass_tracks[i]);
        let output = crate::mkv::default_mux_output(&input);
        let row = |codec: &str, language: &str, name: &str, forced| {
            (
                codec.to_owned(),
                language.to_owned(),
                name.to_owned(),
                forced,
            )
        };
        let video = row("V_FFV1", "und", "", false);
        let english = row("SubStationAlpha", "eng", "Signs & Songs", true);
        let japanese = row("SubStationAlpha", "jpn", "", false);
        let english_pgs = row("HDMV PGS", "eng", "Signs & Songs", true);
        let japanese_pgs = row("HDMV PGS", "jpn", "", false);

        let add = ConvertOptions {
            mode: OutputMode::Add {
                output: output.clone(),
            },
            ..ConvertOptions::default()
        };
        // Both tracks, given in reverse: the PGS tracks still follow the
        // file's order.
        let tracks = [japanese_ass, english_ass];
        let written = convert(&input, &info, &tracks, &add, &()).unwrap();
        assert_eq!(written, std::slice::from_ref(&output));
        assert_eq!(identify(&output), [
            video.clone(),
            english.clone(),
            japanese,
            english_pgs,
            japanese_pgs.clone(),
        ]);

        let error = convert(&input, &info, &tracks, &add, &()).unwrap_err();
        assert!(matches!(error, Error::OutputExists { .. }), "{error:?}");

        let replace = ConvertOptions {
            mode: OutputMode::Replace {
                output: output.clone(),
            },
            overwrite: true,
            ..ConvertOptions::default()
        };
        // Only the Japanese track: the English one stays ASS.
        let tracks = [japanese_ass];
        convert(&input, &info, &tracks, &replace, &()).unwrap();
        assert_eq!(identify(&output), [video, english, japanese_pgs]);
        // Only the input and the muxed copy are left.
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);

        let onto_input = ConvertOptions {
            mode: OutputMode::Add {
                output: input.clone(),
            },
            overwrite: true,
            ..ConvertOptions::default()
        };
        let error =
            convert(&input, &info, &tracks, &onto_input, &()).unwrap_err();
        assert!(matches!(error, Error::OutputIsInput { .. }), "{error:?}");
    }

    /// The file names of the attachments `mkvmerge -J` lists.
    fn attachment_names(path: &Path) -> Vec<String> {
        let output = Command::new("mkvmerge").arg("-J").arg(path).output();
        let output = output.expect("mkvmerge should be installed");
        let json: serde_json::Value =
            serde_json::from_slice(&output.stdout).unwrap();
        json["attachments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|attachment| {
                attachment["file_name"].as_str().unwrap().to_owned()
            })
            .collect()
    }

    /// A file with an ASS track in DejaVu Sans, then one in DejaVu Serif,
    /// with both fonts and a cover image attached.
    fn fixture_with_fonts(dir: &Path) -> PathBuf {
        let mut ffmpeg = Command::new("ffmpeg");
        ffmpeg
            .args(["-loglevel", "error", "-f", "lavfi", "-i"])
            .arg("color=c=black:s=320x180:r=25:d=4");
        let mut mkvmerge = Command::new("mkvmerge");
        let video = dir.join("video.mkv");
        let output = dir.join("fonts.mkv");
        mkvmerge
            .arg("--quiet")
            .arg("--output")
            .arg(&output)
            .arg(&video);
        for family in ["DejaVu Sans", "DejaVu Serif"] {
            let script = dir.join(format!("{family}.ass"));
            fs::write(&script, SCRIPT.replace("sans-serif", family)).unwrap();
            ffmpeg.arg("-i").arg(script);
            let font = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("testdata/fonts")
                .join(format!("{}.ttf", family.replace(' ', "")));
            mkvmerge.arg("--attach-file").arg(font);
        }
        let cover = dir.join("cover.png");
        fs::write(&cover, b"not really a picture").unwrap();
        mkvmerge
            .args(["--attachment-mime-type", "image/png", "--attach-file"])
            .arg(cover);
        let status = ffmpeg
            .args(["-map", "0", "-map", "1", "-map", "2", "-c:v", "ffv1"])
            .args(["-c:s", "copy"])
            .arg(&video)
            .status()
            .expect("ffmpeg should be installed to run this test");
        assert!(status.success(), "ffmpeg failed");
        let status = mkvmerge
            .status()
            .expect("mkvmerge should be installed to run this test");
        assert!(status.success(), "mkvmerge failed");
        output
    }

    #[test]
    #[ignore = "needs ffmpeg and mkvmerge; run with --include-ignored"]
    fn replacing_drops_unused_fonts() {
        let dir = tempfile::tempdir().unwrap();
        let input = fixture_with_fonts(dir.path());
        assert_eq!(attachment_names(&input), [
            "DejaVuSans.ttf",
            "DejaVuSerif.ttf",
            "cover.png"
        ]);
        let info = probe(&input).unwrap();
        let [sans, serif] = [0, 1].map(|i| &info.ass_tracks[i]);
        let output = dir.path().join("out.mkv");
        let options = |mode| ConvertOptions {
            mode,
            overwrite: true,
            ..ConvertOptions::default()
        };
        let add = options(OutputMode::Add {
            output: output.clone(),
        });
        let replace = options(OutputMode::Replace {
            output: output.clone(),
        });

        // Adding keeps every font in use.
        convert(&input, &info, &[serif], &add, &()).unwrap();
        assert_eq!(attachment_names(&output), attachment_names(&input));
        // The Sans track stays, so its font does too.
        convert(&input, &info, &[serif], &replace, &()).unwrap();
        assert_eq!(attachment_names(&output), ["DejaVuSans.ttf", "cover.png"]);
        // No ASS track is left to use a font.
        convert(&input, &info, &[sans, serif], &replace, &()).unwrap();
        assert_eq!(attachment_names(&output), ["cover.png"]);
    }

    /// Asks to stop once the first picture has been encoded.
    #[derive(Default)]
    struct CancelAfterFirst(std::sync::atomic::AtomicBool);

    impl Progress for CancelAfterFirst {
        fn advance(&self, _track: &AssTrackInfo, _position_ms: u64) {
            self.0.store(true, std::sync::atomic::Ordering::Relaxed);
        }

        fn is_cancelled(&self) -> bool {
            self.0.load(std::sync::atomic::Ordering::Relaxed)
        }
    }

    #[test]
    #[ignore = "needs ffmpeg and mkvmerge; run with --include-ignored"]
    fn cancelling_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let input = fixture(dir.path());
        let info = probe(&input).unwrap();
        let tracks = info.ass_tracks.iter().collect::<Vec<_>>();
        let before = fs::read_dir(dir.path()).unwrap().count();
        for mode in [OutputMode::Sidecar, OutputMode::Add {
            output: dir.path().join("out.mkv"),
        }] {
            let options = ConvertOptions {
                mode,
                ..ConvertOptions::default()
            };
            let progress = CancelAfterFirst::default();
            let error = convert(&input, &info, &tracks, &options, &progress)
                .unwrap_err();
            assert!(matches!(error, Error::Cancelled), "{error:?}");
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), before);
        }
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
