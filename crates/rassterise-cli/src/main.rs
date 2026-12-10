//! The `rassterise` command-line tool.

mod convert;
mod progress;
mod render;
mod select;

use std::process::ExitCode;

use clap::{ArgAction, Parser, Subcommand};
use indicatif::MultiProgress;
use indicatif_log_bridge::LogWrapper;
use log::LevelFilter;

/// Convert ASS subtitle tracks in Matroska files to PGS bitmap subtitles.
#[derive(Debug, Parser)]
#[command(name = "rassterise", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,

    /// Log more: -v for details, -vv for debugging, including libass's
    /// font selection.
    #[arg(short, long, action = ArgAction::Count, global = true)]
    verbose: u8,
}

#[derive(Debug, Subcommand)]
enum Command {
    Convert(convert::Args),
    Render(render::Args),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let progress = MultiProgress::new();
    init_logging(cli.verbose, &progress);
    progress::handle_interrupts();
    let result = match cli.command {
        Command::Convert(args) => convert::run(&args, &progress),
        Command::Render(args) => render::run(&args, &progress),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(report) => {
            let cancelled = matches!(
                report.downcast_ref::<rassterise::Error>(),
                Some(rassterise::Error::Cancelled)
            );
            if cancelled {
                eprintln!("Cancelled");
                // The usual status for a program stopped by Ctrl-C.
                ExitCode::from(130)
            } else {
                eprintln!("{report:?}");
                ExitCode::FAILURE
            }
        },
    }
}

/// Send log output through `progress`, so it doesn't break the bars.
/// `RUST_LOG` overrides the level set by `verbose`.
fn init_logging(verbose: u8, progress: &MultiProgress) {
    let level = match verbose {
        0 => LevelFilter::Warn,
        1 => LevelFilter::Info,
        2 => LevelFilter::Debug,
        _ => LevelFilter::Trace,
    };
    let logger = env_logger::Builder::new()
        .filter_level(level)
        .parse_default_env()
        .format_timestamp(None)
        .build();
    let max_level = logger.filter();
    // Only fails if a logger is already set, which can't happen here.
    LogWrapper::new(progress.clone(), logger)
        .try_init()
        .expect("no logger is set yet");
    log::set_max_level(max_level);
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn arguments_are_consistent() {
        Cli::command().debug_assert();
    }
}
