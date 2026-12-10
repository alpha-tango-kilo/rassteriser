//! Choosing which ASS tracks to work on.

use std::io::{IsTerminal, stderr, stdin};

use dialoguer::{MultiSelect, Select, theme::ColorfulTheme};
use miette::{Report, Result, bail, miette};
use rassterise::{lang::is_english, mkv::AssTrackInfo};

/// How tracks were chosen on the command line.
#[derive(Debug, clap::Args)]
pub struct Selection {
    /// Convert this track, by Matroska track number. Repeat for more.
    #[arg(long = "track", value_name = "N", conflicts_with = "all")]
    tracks: Vec<u64>,

    /// Convert every ASS track.
    #[arg(long)]
    all: bool,

    /// Don't ask: convert the English tracks.
    #[arg(short, long)]
    yes: bool,
}

/// The tracks to convert, in file order.
///
/// With `--track` or `--all` those tracks, and a lone track without
/// asking. Otherwise a picker with the English tracks preselected; with
/// `--yes`, or when there's no terminal to ask on, the English tracks.
pub fn choose<'a>(
    tracks: &'a [AssTrackInfo],
    selection: &Selection,
) -> Result<Vec<&'a AssTrackInfo>> {
    if tracks.is_empty() {
        bail!("the file has no ASS subtitle tracks");
    }
    if !selection.tracks.is_empty() {
        return selection
            .tracks
            .iter()
            .map(|&number| find(tracks, number))
            .collect::<Result<Vec<_>>>()
            .map(|mut chosen| {
                chosen.sort_by_key(|track| track.number);
                chosen.dedup_by_key(|track| track.number);
                chosen
            });
    }
    if selection.all || tracks.len() == 1 {
        return Ok(tracks.iter().collect());
    }

    let english = tracks.iter().map(is_english).collect::<Vec<_>>();
    if selection.yes || !interactive() {
        let chosen = tracks
            .iter()
            .zip(&english)
            .filter_map(|(track, &english)| english.then_some(track))
            .collect::<Vec<_>>();
        if chosen.is_empty() {
            return Err(miette!(
                help = format!(
                    "choose tracks with --track or --all:\n{}",
                    listing(tracks)
                ),
                "none of the ASS tracks is in English"
            ));
        }
        return Ok(chosen);
    }

    let labels = tracks.iter().map(label).collect::<Vec<_>>();
    let picked = MultiSelect::with_theme(&ColorfulTheme::default())
        .with_prompt("Tracks to convert (space to toggle, enter to confirm)")
        .items(&labels)
        .defaults(&english)
        .interact()
        .map_err(picker_error)?;
    if picked.is_empty() {
        bail!("no tracks were selected");
    }
    Ok(picked.into_iter().map(|index| &tracks[index]).collect())
}

/// One track to work on: `number` if given, a lone track without asking,
/// otherwise a picker starting on the first English track. Without a
/// terminal to ask on, the first English track.
pub fn choose_one(
    tracks: &[AssTrackInfo],
    number: Option<u64>,
) -> Result<&AssTrackInfo> {
    if tracks.is_empty() {
        bail!("the file has no ASS subtitle tracks");
    }
    if let Some(number) = number {
        return find(tracks, number);
    }
    if let [track] = tracks {
        return Ok(track);
    }
    let first_english = tracks.iter().position(is_english);
    if !interactive() {
        return first_english.map(|index| &tracks[index]).ok_or_else(|| {
            miette!(
                help = format!(
                    "choose a track with --track:\n{}",
                    listing(tracks)
                ),
                "none of the ASS tracks is in English"
            )
        });
    }
    let labels = tracks.iter().map(label).collect::<Vec<_>>();
    let picked = Select::with_theme(&ColorfulTheme::default())
        .with_prompt("Track to render")
        .items(&labels)
        .default(first_english.unwrap_or(0))
        .interact()
        .map_err(picker_error)?;
    Ok(&tracks[picked])
}

/// Whether there's a terminal to show a picker on.
fn interactive() -> bool {
    stdin().is_terminal() && stderr().is_terminal()
}

/// A picker failure, or [`Cancelled`](rassterise::Error::Cancelled) when
/// Ctrl-C interrupted it.
fn picker_error(error: dialoguer::Error) -> Report {
    let dialoguer::Error::IO(error) = error;
    match error.kind() {
        std::io::ErrorKind::Interrupted => {
            Report::new(rassterise::Error::Cancelled)
        },
        _ => miette!("the track picker failed: {error}"),
    }
}

/// The track with Matroska track `number`.
fn find(tracks: &[AssTrackInfo], number: u64) -> Result<&AssTrackInfo> {
    tracks
        .iter()
        .find(|track| track.number == number)
        .ok_or_else(|| {
            miette!(
                help = format!("the ASS tracks are:\n{}", listing(tracks)),
                "track {number} is not an ASS track"
            )
        })
}

/// One line per track.
fn listing(tracks: &[AssTrackInfo]) -> String {
    tracks
        .iter()
        .map(|track| format!("  {}", label(track)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `#3 en-GB "Signs & Songs" [default, forced]`.
pub fn label(track: &AssTrackInfo) -> String {
    let language = track.language_bcp47.as_deref().unwrap_or(&track.language);
    let mut label = format!("#{} {language}", track.number);
    if let Some(name) = &track.name {
        label.push_str(&format!(" {name:?}"));
    }
    let flags = [(track.default, "default"), (track.forced, "forced")]
        .into_iter()
        .filter_map(|(set, flag)| set.then_some(flag))
        .collect::<Vec<_>>();
    if !flags.is_empty() {
        label.push_str(&format!(" [{}]", flags.join(", ")));
    }
    label
}
