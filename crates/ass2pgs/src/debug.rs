//! Writing the rendered pictures of a track as PNG files, to see what goes
//! into the PGS encoder.

use std::{
    fmt::Write as _,
    fs::{self, File},
    io::BufWriter,
    ops::Range,
    path::{Path, PathBuf},
};

use pgs_encoder::{QuantizeOptions, RgbaImage, quantize};

use crate::{
    Error, Result,
    mkv::{AssTrackInfo, MkvInfo, read_blocks, read_fonts},
    pipeline::{Progress, TrackInput, VideoFormat},
    render::{Renderer, RendererConfig, Track},
    timeline::Timeline,
};

/// What to write.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DumpOptions {
    /// Only render frames whose time falls in this range, in milliseconds.
    pub range_ms: Option<Range<u64>>,
    /// The video frame rate, overriding the file's.
    pub fps: Option<f64>,
    /// Also write each picture after palette reduction, as `*_pgs.png`.
    pub quantized: bool,
    /// How pictures are reduced to a palette for `quantized`.
    pub quantize: QuantizeOptions,
    /// Write into a directory that already has files in it.
    pub overwrite: bool,
    /// An RGB colour to draw the pictures over, or `None` to keep them
    /// transparent where nothing is drawn. Palette reduction for
    /// `quantized` happens first, so it isn't affected.
    pub background: Option<[u8; 3]>,
}

/// What was written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DumpSummary {
    /// Pictures written as PNG.
    pub pictures: usize,
    /// Points where the screen clears, listed only in the index.
    pub clears: usize,
}

/// Render `track` of the Matroska file at `input` and write a PNG into
/// `out_dir` for each distinct picture: exactly where the encoder would
/// start a new PGS display set.
///
/// Files are named `<sequence>_<HH-MM-SS.mmm>_f<frame>.png`. `index.tsv`
/// lists every change, including the points where the screen clears.
///
/// # Errors
///
/// - [`Error::NoVideo`] if the file has no video track.
/// - [`Error::OutputNotEmpty`] if `out_dir` has files in it and
///   [`DumpOptions::overwrite`] is off.
/// - [`Error::Cancelled`] if `progress` asks to stop. Images already written
///   are kept, but there is no index.
/// - Errors from reading the file, rendering, or writing the images.
pub fn dump_renders(
    input: &Path,
    info: &MkvInfo,
    track: &AssTrackInfo,
    out_dir: &Path,
    options: &DumpOptions,
    progress: &dyn Progress,
) -> Result<DumpSummary> {
    let video = info.video.as_ref().ok_or_else(|| Error::NoVideo {
        path: input.to_owned(),
    })?;
    let format = VideoFormat::new(video, options.fps)?;
    prepare_directory(out_dir, options.overwrite)?;

    let header = track.header()?;
    let blocks = read_blocks(input, &[track])?
        .remove(&track.number)
        .unwrap_or_default();
    let fonts = read_fonts(input)?;
    let track_input = TrackInput {
        track,
        header: &header,
        blocks: &blocks,
        fonts: &fonts,
    };
    let library = track_input.library()?;
    let mut ass_track = Track::new(&library)?;
    let end_ms = track_input.load(&mut ass_track)?;
    let (width, height) = (format.width, format.height);
    let mut renderer =
        Renderer::new(&library, &RendererConfig::new(width, height))?;

    let end_ms = match &options.range_ms {
        Some(range) => end_ms.min(range.end),
        None => end_ms,
    };
    progress.start(track, end_ms);
    let timeline = Timeline::new(
        &mut renderer,
        &mut ass_track,
        usize::from(width),
        usize::from(height),
        format.frame_duration,
        options.range_ms.clone(),
    );
    let mut summary = DumpSummary::default();
    let mut index = String::from("sequence\ttime\tframe\tpicture\n");
    for (sequence, raster) in (1..).zip(timeline) {
        if progress.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let picture = match &raster.image {
            Some(image) => {
                summary.pictures += 1;
                let stem = format!(
                    "{sequence:04}_{}_f{}",
                    timestamp(raster.time_ms, '-'),
                    raster.frame
                );
                let file = format!("{stem}.png");
                write_png(&out_dir.join(&file), image, options.background)?;
                if options.quantized {
                    let indexed = quantize(image, options.quantize).map_err(
                        |source| Error::Encode {
                            track: track.number,
                            source,
                        },
                    )?;
                    let path = out_dir.join(format!("{stem}_pgs.png"));
                    write_png(&path, &indexed.to_rgba(), options.background)?;
                }
                file
            },
            None => {
                summary.clears += 1;
                "clear".to_owned()
            },
        };
        writeln!(
            index,
            "{sequence}\t{}\t{}\t{picture}",
            timestamp(raster.time_ms, ':'),
            raster.frame
        )
        .expect("writing to a String can't fail");
        progress.advance(track, raster.time_ms);
    }
    let index_path = out_dir.join("index.tsv");
    fs::write(&index_path, index).map_err(|source| Error::Write {
        path: index_path,
        source,
    })?;
    progress.finish(track);
    Ok(summary)
}

/// Create `dir`, or check an existing one is empty.
fn prepare_directory(dir: &Path, overwrite: bool) -> Result<()> {
    let write_error = |source| Error::Write {
        path: dir.to_owned(),
        source,
    };
    fs::create_dir_all(dir).map_err(write_error)?;
    let has_files = fs::read_dir(dir).map_err(write_error)?.next().is_some();
    if has_files && !overwrite {
        return Err(Error::OutputNotEmpty {
            path: dir.to_owned(),
        });
    }
    Ok(())
}

/// `HH:MM:SS.mmm`, with `separator` between the hours, minutes and
/// seconds.
fn timestamp(ms: u64, separator: char) -> String {
    let (seconds, ms) = (ms / 1000, ms % 1000);
    let (minutes, seconds) = (seconds / 60, seconds % 60);
    let (hours, minutes) = (minutes / 60, minutes % 60);
    format!("{hours:02}{separator}{minutes:02}{separator}{seconds:02}.{ms:03}")
}

fn write_png(
    path: &Path,
    image: &RgbaImage,
    background: Option<[u8; 3]>,
) -> Result<()> {
    let png_error = |source| Error::Png {
        path: path.to_owned(),
        source,
    };
    let file = File::create(path).map_err(|source| Error::Write {
        path: PathBuf::from(path),
        source,
    })?;
    let width = u32::try_from(image.width).expect("canvases fit in u16");
    let height = u32::try_from(image.height).expect("canvases fit in u16");
    let mut encoder = png::Encoder::new(BufWriter::new(file), width, height);
    let (color_type, bytes) = png_pixels(image, background);
    encoder.set_color(color_type);
    encoder.set_depth(png::BitDepth::Eight);
    // Level 9 DEFLATE with adaptive filtering: the smallest files png makes.
    encoder.set_compression(png::Compression::High);
    let mut writer = encoder.write_header().map_err(png_error)?;
    writer.write_image_data(&bytes).map_err(png_error)?;
    writer.finish().map_err(png_error)
}

/// The image as RGBA bytes, or as opaque RGB blended over `background`.
fn png_pixels(
    image: &RgbaImage,
    background: Option<[u8; 3]>,
) -> (png::ColorType, Vec<u8>) {
    let Some(background) = background else {
        let bytes = image
            .pixels
            .iter()
            .flat_map(|pixel| [pixel.r, pixel.g, pixel.b, pixel.a])
            .collect();
        return (png::ColorType::Rgba, bytes);
    };
    let bytes = image
        .pixels
        .iter()
        .flat_map(|pixel| {
            let alpha = u16::from(pixel.a);
            let blend = |color: u8, under: u8| {
                let mixed =
                    u16::from(color) * alpha + u16::from(under) * (255 - alpha);
                u8::try_from((mixed + 127) / 255).expect("a weighted average")
            };
            [
                blend(pixel.r, background[0]),
                blend(pixel.g, background[1]),
                blend(pixel.b, background[2]),
            ]
        })
        .collect();
    (png::ColorType::Rgb, bytes)
}

#[cfg(test)]
mod tests {
    use pgs_encoder::Rgba;

    use super::*;
    use crate::{mkv::probe, pipeline::tests::fixture};

    /// The picture column of `index.tsv` in `dir`, and the files there.
    fn written(dir: &Path) -> (Vec<String>, Vec<String>) {
        let index = fs::read_to_string(dir.join("index.tsv")).unwrap();
        let pictures = index
            .lines()
            .skip(1)
            .map(|line| line.rsplit('\t').next().unwrap().to_owned())
            .collect();
        let mut files = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        files.sort();
        (pictures, files)
    }

    #[test]
    #[ignore = "needs ffmpeg; run with --include-ignored"]
    fn writes_each_distinct_picture() {
        let dir = tempfile::tempdir().unwrap();
        let input = fixture(dir.path());
        let info = probe(&input).unwrap();
        let track = &info.ass_tracks[0];

        // "Hello" from 1 s, "World" from 2 s, cleared at 3 s.
        let out = dir.path().join("all");
        let summary = dump_renders(
            &input,
            &info,
            track,
            &out,
            &DumpOptions::default(),
            &(),
        )
        .unwrap();
        assert_eq!(summary, DumpSummary {
            pictures: 2,
            clears: 1
        });
        let (pictures, files) = written(&out);
        assert_eq!(pictures, [
            "0001_00-00-01.000_f25.png",
            "0002_00-00-02.000_f50.png",
            "clear"
        ]);
        assert_eq!(files, [
            "0001_00-00-01.000_f25.png",
            "0002_00-00-02.000_f50.png",
            "index.tsv"
        ]);
        let decoder = png::Decoder::new(std::io::BufReader::new(
            File::open(out.join(&files[0])).unwrap(),
        ));
        let info = decoder.read_info().unwrap();
        assert_eq!((info.info().width, info.info().height), (320, 180));

        // The directory now has files in it.
        let error = dump_renders(
            &input,
            &probe(&input).unwrap(),
            track,
            &out,
            &DumpOptions::default(),
            &(),
        )
        .unwrap_err();
        assert!(matches!(error, Error::OutputNotEmpty { .. }), "{error:?}");
        // Halfway through "Hello", until just before the clear.
        let out = dir.path().join("range");
        let options = DumpOptions {
            range_ms: Some(1500..3000),
            quantized: true,
            ..DumpOptions::default()
        };
        let info = probe(&input).unwrap();
        dump_renders(&input, &info, track, &out, &options, &()).unwrap();
        let (pictures, files) = written(&out);
        assert_eq!(pictures, [
            "0001_00-00-01.520_f38.png",
            "0002_00-00-02.000_f50.png"
        ]);
        assert_eq!(files, [
            "0001_00-00-01.520_f38.png",
            "0001_00-00-01.520_f38_pgs.png",
            "0002_00-00-02.000_f50.png",
            "0002_00-00-02.000_f50_pgs.png",
            "index.tsv"
        ]);
    }

    #[test]
    fn backgrounds() {
        let image = RgbaImage {
            width: 3,
            height: 1,
            pixels: vec![
                Rgba::new(0, 0, 0, 0),
                Rgba::new(255, 255, 255, 255),
                Rgba::new(255, 0, 0, 128),
            ],
        };
        let (color_type, bytes) = png_pixels(&image, None);
        assert_eq!(color_type, png::ColorType::Rgba);
        assert_eq!(bytes, [0, 0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 128]);

        let (color_type, bytes) = png_pixels(&image, Some([0, 0, 255]));
        assert_eq!(color_type, png::ColorType::Rgb);
        // Transparent shows the background; half-red over blue mixes.
        assert_eq!(bytes, [0, 0, 255, 255, 255, 255, 128, 0, 127]);
    }

    #[test]
    fn timestamps() {
        assert_eq!(timestamp(0, ':'), "00:00:00.000");
        assert_eq!(timestamp(83_456, '-'), "00-01-23.456");
        assert_eq!(timestamp(36_000_001, ':'), "10:00:00.001");
    }
}
