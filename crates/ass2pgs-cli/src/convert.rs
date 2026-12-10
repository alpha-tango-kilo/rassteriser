//! `ass2pgs convert`: write PGS versions of ASS tracks.

use std::{collections::HashMap, path::PathBuf, time::Duration};

use ass2pgs::{
    mkv::{AssTrackInfo, default_mux_output, probe},
    pgs_encoder::QuantizeOptions,
    pipeline::{ConvertOptions, OutputMode, Progress, convert},
};
use clap::ValueEnum;
use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use miette::{Result, bail};

use crate::select::{self, Selection};

/// Convert ASS subtitle tracks to PGS.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// The Matroska file to read. It is never modified.
    input: PathBuf,

    /// Where the PGS tracks go.
    #[arg(long, value_enum, default_value_t = Mode::Sidecar)]
    mode: Mode,

    /// The new Matroska file for add and replace [default:
    /// <stem>.pgs.mkv next to the input]
    #[arg(short, long, value_name = "FILE")]
    output: Option<PathBuf>,

    #[command(flatten)]
    selection: Selection,

    /// Overwrite output files that already exist.
    #[arg(long)]
    force: bool,

    /// The video frame rate, if the file's is missing or wrong.
    #[arg(long)]
    fps: Option<f64>,

    /// Dithering when reducing pictures to 255 colours, from 0 (none) to
    /// 1. Smooths gradients, but makes the stream larger.
    #[arg(long, value_name = "LEVEL", default_value_t = 0.0,
          value_parser = parse_dither)]
    dither: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum Mode {
    /// A standalone .sup file per track, next to the input.
    Sidecar,
    /// A new Matroska file with the PGS tracks added.
    Add,
    /// A new Matroska file with the converted ASS tracks replaced by PGS.
    Replace,
}

pub fn run(args: &Args, progress: &MultiProgress) -> Result<()> {
    let output = || {
        args.output
            .clone()
            .unwrap_or_else(|| default_mux_output(&args.input))
    };
    let mode = match args.mode {
        Mode::Sidecar => {
            if args.output.is_some() {
                bail!(
                    help = "sidecar files are named after the input; use \
                            --mode add or --mode replace to write a new \
                            Matroska file",
                    "--output only applies to the add and replace modes"
                );
            }
            OutputMode::Sidecar
        },
        Mode::Add => OutputMode::Add { output: output() },
        Mode::Replace => OutputMode::Replace { output: output() },
    };

    let info = probe(&args.input)?;
    let tracks = select::choose(&info.ass_tracks, &args.selection)?;
    let options = ConvertOptions {
        mode,
        overwrite: args.force,
        fps: args.fps,
        quantize: QuantizeOptions {
            dithering: args.dither,
        },
    };
    let bars = Bars::new(progress, &tracks);
    let written = convert(&args.input, &info, &tracks, &options, &bars)?;
    for path in written {
        println!("{}", path.display());
    }
    Ok(())
}

fn parse_dither(text: &str) -> Result<f32, String> {
    let level = text.parse::<f32>().map_err(|error| error.to_string())?;
    if (0.0..=1.0).contains(&level) {
        Ok(level)
    } else {
        Err("must be between 0 and 1".to_owned())
    }
}

/// A progress bar per track, measured in milliseconds of the track.
struct Bars {
    bars: HashMap<u64, ProgressBar>,
}

impl Bars {
    fn new(progress: &MultiProgress, tracks: &[&AssTrackInfo]) -> Self {
        let style = ProgressStyle::with_template(
            "{prefix} [{bar:30}] {percent:>3}% {elapsed_precise} {msg}",
        )
        .expect("the template is valid")
        .progress_chars("=> ");
        let bars = tracks
            .iter()
            .map(|track| {
                let bar = progress.add(ProgressBar::no_length());
                bar.set_style(style.clone());
                bar.set_prefix(select::label(track));
                bar.set_message("waiting");
                (track.number, bar)
            })
            .collect();
        Self { bars }
    }
}

impl Progress for Bars {
    fn start(&self, track: &AssTrackInfo, end_ms: u64) {
        let bar = &self.bars[&track.number];
        bar.set_length(end_ms);
        bar.set_message("rendering");
        bar.enable_steady_tick(Duration::from_millis(250));
    }

    fn advance(&self, track: &AssTrackInfo, position_ms: u64) {
        self.bars[&track.number].set_position(position_ms);
    }

    fn finish(&self, track: &AssTrackInfo) {
        let bar = &self.bars[&track.number];
        bar.set_position(bar.length().unwrap_or_default());
        bar.finish_with_message("done");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dither_range() {
        assert_eq!(parse_dither("0"), Ok(0.0));
        assert_eq!(parse_dither("0.5"), Ok(0.5));
        assert_eq!(parse_dither("1"), Ok(1.0));
        for bad in ["-0.1", "1.5", "NaN", "lots"] {
            assert!(parse_dither(bad).is_err(), "{bad}");
        }
    }
}
