//! Progress bars for tracks being rendered, and stopping on Ctrl-C.

use std::{
    collections::HashMap,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use rassterise::{mkv::AssTrackInfo, pipeline::Progress};

use crate::select;

/// Set when the user asks to stop, by Ctrl-C or a termination signal.
static CANCELLED: AtomicBool = AtomicBool::new(false);

/// Stop cleanly on the first Ctrl-C (or SIGTERM or SIGHUP), so temporary
/// files are removed, and at once on the second.
pub fn handle_interrupts() {
    let result = ctrlc::set_handler(|| {
        if CANCELLED.swap(true, Ordering::Relaxed) {
            std::process::exit(130);
        }
        log::warn!("stopping; press Ctrl-C again to quit at once");
    });
    if let Err(error) = result {
        log::warn!("Ctrl-C won't clean up temporary files: {error}");
    }
}

/// A progress bar per track, measured in milliseconds of the track.
pub struct Bars {
    bars: HashMap<u64, ProgressBar>,
}

impl Bars {
    pub fn new(progress: &MultiProgress, tracks: &[&AssTrackInfo]) -> Self {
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

    fn is_cancelled(&self) -> bool {
        CANCELLED.load(Ordering::Relaxed)
    }
}
