//! `ass2pgs render`: write the rendered pictures of a track as PNG files.

use std::path::PathBuf;

use ass2pgs::{
    debug::{DumpOptions, dump_renders},
    mkv::probe,
};
use indicatif::MultiProgress;
use miette::{Result, bail};

use crate::{progress::Bars, select};

/// Write a PNG of each distinct rendered picture of an ASS track, for
/// inspecting what goes into the PGS encoder.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// The Matroska file to read.
    input: PathBuf,

    /// The track to render, by Matroska track number.
    #[arg(long = "track", value_name = "N")]
    track: Option<u64>,

    /// Start of the time range, as [[HH:]MM:]SS[.fff].
    #[arg(long, value_name = "TS", value_parser = parse_timestamp)]
    from: Option<u64>,

    /// End of the time range (exclusive), as [[HH:]MM:]SS[.fff].
    #[arg(long, value_name = "TS", value_parser = parse_timestamp)]
    to: Option<u64>,

    /// The directory to write to [default: ./<stem>.renders]
    #[arg(long, value_name = "DIR")]
    out: Option<PathBuf>,

    /// Also write each picture after palette reduction, as *_pgs.png.
    #[arg(long)]
    quantized: bool,

    /// Write into a directory that already has files in it.
    #[arg(long)]
    force: bool,

    /// The video frame rate, if the file's is missing or wrong.
    #[arg(long)]
    fps: Option<f64>,
}

pub fn run(args: &Args, progress: &MultiProgress) -> Result<()> {
    let range_ms = match (args.from, args.to) {
        (None, None) => None,
        (from, to) => {
            let (from, to) = (from.unwrap_or(0), to.unwrap_or(u64::MAX));
            if from >= to {
                bail!("--from must be before --to");
            }
            Some(from..to)
        },
    };
    let out = args.out.clone().unwrap_or_else(|| {
        let stem = args.input.file_stem().unwrap_or_default();
        let mut name = stem.to_owned();
        name.push(".renders");
        PathBuf::from(name)
    });

    let info = probe(&args.input)?;
    let track = select::choose_one(&info.ass_tracks, args.track)?;
    let options = DumpOptions {
        range_ms,
        fps: args.fps,
        quantized: args.quantized,
        overwrite: args.force,
        ..DumpOptions::default()
    };
    let bars = Bars::new(progress, &[track]);
    let summary =
        dump_renders(&args.input, &info, track, &out, &options, &bars)?;
    let plural = |count: usize, noun: &str| match count {
        1 => format!("1 {noun}"),
        _ => format!("{count} {noun}s"),
    };
    println!(
        "{} and {} written to {}",
        plural(summary.pictures, "picture"),
        plural(summary.clears, "clear"),
        out.display()
    );
    Ok(())
}

/// Milliseconds from `[[HH:]MM:]SS[.fff]`.
fn parse_timestamp(text: &str) -> Result<u64, String> {
    let invalid = || format!("{text:?} is not a time like 1:23.5 or 01:02:03");
    let (whole, fraction) = match text.split_once('.') {
        Some((_, "")) => return Err(invalid()),
        Some(split) => split,
        None => (text, ""),
    };
    if fraction.len() > 3 || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid());
    }
    let ms = format!("{fraction:0<3}").parse::<u64>().unwrap_or(0);

    let parts = whole.split(':').collect::<Vec<_>>();
    if parts.len() > 3 {
        return Err(invalid());
    }
    let mut total = 0u64;
    for (index, part) in parts.iter().enumerate() {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid());
        }
        let value = part.parse::<u64>().map_err(|_| invalid())?;
        // Minutes and seconds after a larger unit must be under 60.
        if index > 0 && value >= 60 {
            return Err(invalid());
        }
        total = total
            .checked_mul(60)
            .and_then(|total| total.checked_add(value))
            .ok_or_else(invalid)?;
    }
    total
        .checked_mul(1000)
        .and_then(|total| total.checked_add(ms))
        .ok_or_else(invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps() {
        let cases = [
            ("0", 0),
            ("5", 5_000),
            ("90", 90_000),
            ("1:23.5", 83_500),
            ("01:23.456", 83_456),
            ("1:02:03", 3_723_000),
            ("00:01:23.500", 83_500),
            ("2.05", 2_050),
        ];
        for (text, ms) in cases {
            assert_eq!(parse_timestamp(text), Ok(ms), "{text}");
        }
        for bad in [
            "", "1:", ":5", "1:60", "1:2:3:4", "1.2345", "1.", "-1", "a",
            "1:5x",
        ] {
            assert!(parse_timestamp(bad).is_err(), "{bad}");
        }
    }
}
