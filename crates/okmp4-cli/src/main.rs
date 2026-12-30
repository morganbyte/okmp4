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
mod list;
mod menu;
mod tools;
mod ui;

use std::io::Write;
use std::process::ExitCode;
use std::time::Instant;

use clap::Parser;
use indicatif::HumanBytes;
use okmp4_core::{Error, Listing, Options, Preferences, VideoLink, download, list as look_up};
use tokio_util::sync::CancellationToken;

use crate::args::{Args, Command};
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
    match args.command {
        Some(Command::Doctor) => return tools::doctor().await,
        Some(Command::Update) => return tools::update(&cancel, &ui).await,
        Some(Command::Completions { shell }) => {
            // Closing the pipe early is not an error.
            let _ = std::io::stdout().write_all(&args::completions(shell));
            return ExitCode::SUCCESS;
        }
        None => {}
    }
    let mut options = Options {
        output: args.output,
        connections: args.connections.into(),
        force: args.force,
        preferences: Preferences {
            max: args.max,
            compat: args.compat,
            audio_only: args.audio,
        },
        cookies_from_browser: args.cookies_from_browser,
        auto_install: !args.no_auto_install,
        ..Options::default()
    };
    let src = args.src.expect("required without a command");
    let mut link: VideoLink = match src.parse() {
        Ok(link) => link,
        Err(error) => return fail(&error),
    };

    if args.list {
        let mut result = look_up(&link, &options, &cancel, |event| ui.handle(event)).await;
        // The formats of the only video say more than its name.
        if let Ok(Listing::Page(videos)) = &result
            && let [video] = videos.as_slice()
        {
            result = look_up(&video.link, &options, &cancel, |event| ui.handle(event)).await;
        }
        return match result {
            Ok(listing) => {
                let _ = write!(std::io::stdout(), "{}", list::render(&listing));
                ExitCode::SUCCESS
            }
            Err(error) => fail(&error),
        };
    }

    if !args.best && !args.quiet && menu::is_possible() {
        let automatic = args.audio || args.compat || args.max.is_some();
        // This takes a few requests more, but small ones.
        let mut listing = match look_up(&link, &options, &cancel, |event| ui.handle(event)).await {
            Ok(listing) => listing,
            Err(error) => return fail(&error),
        };
        let mut decided = automatic;
        if let Listing::Page(videos) = &listing {
            let picked = tokio::task::block_in_place(|| menu::ask_video(videos, automatic));
            let Some(picked) = picked else {
                return fail(&Error::Cancelled);
            };
            link = videos[picked.index].link.clone();
            if let Some(preferences) = picked.preferences.filter(|_| !automatic) {
                options.preferences = preferences;
                decided = true;
            }
            if !decided {
                listing = match look_up(&link, &options, &cancel, |event| ui.handle(event)).await {
                    Ok(listing) => listing,
                    Err(error) => return fail(&error),
                };
            }
        }
        let choices = menu::choices(&listing);
        if !decided && !choices.is_empty() {
            match tokio::task::block_in_place(|| menu::ask(&choices)) {
                Some(preferences) => options.preferences = preferences,
                None => return fail(&Error::Cancelled),
            }
        }
    }

    let started = Instant::now();
    let result = download(&link, &options, &cancel, |event| ui.handle(event)).await;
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
        Err(error) => fail(&error),
    }
}

fn fail(error: &Error) -> ExitCode {
    say!("error: {error}");
    if let Some(hint) = hint(error) {
        say!("{hint}");
    }
    ExitCode::from(exit_code(error))
}

fn exit_code(error: &Error) -> u8 {
    match error {
        Error::InvalidUrl(_) => 2,
        Error::Status { .. } | Error::Network(_) | Error::Changed | Error::Downloader(_) => 3,
        Error::Unsupported(_) | Error::Extraction(_) => 4,
        Error::Drm => 5,
        Error::MissingProgram(_)
        | Error::BadChecksum(_)
        | Error::BadSignature(_)
        | Error::BrokenProgram(_) => 6,
        Error::Cancelled => 130,
        _ => 1,
    }
}

fn hint(error: &Error) -> Option<&'static str> {
    Some(match error {
        Error::InvalidUrl(_) => "Links look like https://example.com/video.mp4",
        Error::Status { status: 401 | 403 } => {
            "The site may block automatic visits or need you to log in, or the link may have expired."
        }
        Error::Status { status: 404 | 410 } => "The video is no longer there. Check the link.",
        Error::Status { .. } | Error::Network(_) => "Run the same command to try again.",
        Error::AlreadyExists(_) => {
            "Use --force to overwrite it, or --output to choose another name."
        }
        Error::PartialConflict(_) => {
            "Use --output to choose another name, or --force to discard the unfinished one."
        }
        Error::MissingProgram(_) => {
            "Install it with your package manager, or let okmp4 do it by omitting --no-auto-install."
        }
        Error::BadChecksum(_) => {
            "Try again. If it keeps failing, install that program with your package manager."
        }
        Error::BrokenProgram(_) => {
            "The installed copy was kept. Install a newer one with your package manager."
        }
        Error::Extraction(_) => {
            "The site may have changed. If you use a yt-dlp of your own, try updating it."
        }
        Error::Downloader(_) => {
            "Run the same command to try again. What yt-dlp downloaded is kept."
        }
        Error::Joining(_) => {
            "The downloaded data was kept. Try --compat or an --output ending in .mkv."
        }
        Error::Cancelled => "Run the same command to continue.",
        _ => return None,
    })
}
