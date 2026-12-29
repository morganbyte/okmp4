//! `okmp4`: paste a link, get the video.

/// Like `eprintln!`, but does not panic if nobody is reading, so that closing
/// the pipe does not abort a download.
macro_rules! say {
    ($($arg:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), $($arg)*);
    }};
}

mod args;
mod ui;

use std::io::Write;
use std::process::ExitCode;
use std::time::Instant;

use clap::Parser;
use indicatif::HumanBytes;
use okmp4_core::{Error, Options, download};
use tokio_util::sync::CancellationToken;

use crate::args::Args;
use crate::ui::Ui;

#[tokio::main]
async fn main() -> ExitCode {
    let args = Args::parse();
    let cancel = CancellationToken::new();
    tokio::spawn({
        let cancel = cancel.clone();
        async move {
            // The first Ctrl+C saves progress. The second one does not wait.
            while tokio::signal::ctrl_c().await.is_ok() {
                if cancel.is_cancelled() {
                    std::process::exit(130);
                }
                cancel.cancel();
            }
        }
    });

    let ui = Ui::new(args.quiet);
    let options = Options {
        output: args.output,
        connections: args.connections.into(),
        force: args.force,
        ..Options::default()
    };
    let started = Instant::now();
    let result = download(&args.url, &options, &cancel, |event| ui.handle(event)).await;
    ui.finish();
    match result {
        Ok(done) => {
            if !args.quiet {
                let seconds = started.elapsed().as_secs_f64();
                say!("Done: {} in {seconds:.1}s", HumanBytes(done.size));
            }
            let _ = writeln!(std::io::stdout(), "{}", done.path.display());
            ExitCode::SUCCESS
        }
        Err(error) => {
            say!("error: {error}");
            if let Some(hint) = hint(&error) {
                say!("{hint}");
            }
            ExitCode::from(exit_code(&error))
        }
    }
}

fn exit_code(error: &Error) -> u8 {
    match error {
        Error::InvalidUrl(_) => 2,
        Error::Status { .. } | Error::Network(_) | Error::Changed => 3,
        Error::Unsupported(_) => 4,
        Error::Cancelled => 130,
        _ => 1,
    }
}

fn hint(error: &Error) -> Option<&'static str> {
    Some(match error {
        Error::InvalidUrl(_) => "Links look like https://example.com/video.mp4",
        Error::Status { status: 401 | 403 } => {
            "The link may have expired, or need you to be logged in. Try copying it again."
        }
        Error::Status { status: 404 | 410 } => "The video is no longer there. Check the link.",
        Error::Status { .. } | Error::Network(_) => "Run the same command to try again.",
        Error::AlreadyExists(_) => {
            "Use --force to overwrite it, or --output to choose another name."
        }
        Error::PartialConflict(_) => {
            "Use --output to choose another name, or --force to discard the unfinished one."
        }
        Error::Cancelled => "Run the same command to continue.",
        _ => return None,
    })
}
