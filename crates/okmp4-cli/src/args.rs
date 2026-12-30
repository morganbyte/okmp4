//! Command-line interface definition.
//!
//! `docs/cli.md` is generated from this file. See the test at the end.

use std::path::PathBuf;

use clap::{CommandFactory, Parser, Subcommand, ValueEnum, ValueHint};
use clap_complete::Shell;

/// What to do instead of downloading.
#[derive(Debug, Clone, Copy, Subcommand)]
pub(crate) enum Command {
    /// Show the programs that okmp4 uses and where they come from
    Doctor,
    /// Update the copy of yt-dlp that okmp4 keeps
    Update,
    /// Print the script that completes okmp4 commands in a shell
    Completions {
        /// Shell to write it for
        shell: ShellName,
    },
}

/// The shells that have a completion script.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum ShellName {
    Bash,
    Zsh,
    Fish,
}

/// The completion script for `shell`, from the same definition as the help.
pub(crate) fn completions(shell: ShellName) -> Vec<u8> {
    let generator = match shell {
        ShellName::Bash => Shell::Bash,
        ShellName::Zsh => Shell::Zsh,
        ShellName::Fish => Shell::Fish,
    };
    let mut script = Vec::new();
    clap_complete::generate(generator, &mut Args::command(), "okmp4", &mut script);
    // The generator of fish leaves out the values of arguments without a flag.
    if let ShellName::Fish = shell {
        let names: Vec<String> = ShellName::value_variants()
            .iter()
            .filter_map(|s| Some(s.to_possible_value()?.get_name().to_owned()))
            .collect();
        let line = format!(
            "complete -c okmp4 -n \"__fish_okmp4_using_subcommand completions\" -f -a \"{}\"\n",
            names.join(" ")
        );
        script.extend_from_slice(line.as_bytes());
    }
    script
}

/// Paste a link, get the video.
#[derive(Debug, Parser)]
#[command(
    name = "okmp4",
    version,
    about,
    after_long_help = AFTER_HELP,
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true
)]
pub(crate) struct Args {
    /// Link to the video or to the page that shows it, in single quotes
    ///
    /// Without quotes, the shell gives "&" and "?" a meaning of their own and
    /// cuts or rejects the link.
    #[arg(short, long, value_name = "URL", required = true, value_hint = ValueHint::Url)]
    pub src: Option<String>,

    #[command(subcommand)]
    pub command: Option<Command>,

    /// Where to save it: a file, or a directory
    ///
    /// A path is a directory if it already exists as one or ends in "/".
    /// By default the video goes to the current directory with its own name.
    #[arg(short, long, value_name = "PATH", value_hint = ValueHint::AnyPath)]
    pub output: Option<PathBuf>,

    /// Take the best quality without asking
    ///
    /// Normally okmp4 shows a menu when a page has several videos, or a video
    /// has several qualities. It never asks when it runs from a script.
    #[arg(short, long, conflicts_with_all = ["max", "compat"])]
    pub best: bool,

    /// Highest resolution to download, such as 1080p or 4k, without asking
    ///
    /// If everything is larger, okmp4 takes the smallest.
    #[arg(short, long, value_name = "RESOLUTION", value_parser = parse_resolution)]
    pub max: Option<u32>,

    /// Prefer formats that play anywhere (H.264 and AAC), without asking
    #[arg(long)]
    pub compat: bool,

    /// Download only the sound, without asking
    ///
    /// The sound is not re-encoded: it is saved as M4A, or MKA when its format
    /// does not belong there.
    #[arg(short, long, conflicts_with = "max")]
    pub audio: bool,

    /// Use the session of a browser, for videos that need you to log in
    ///
    /// BROWSER is brave, chrome, chromium, edge, firefox, opera, safari,
    /// vivaldi or whale, optionally followed by ":PROFILE". It applies to web
    /// pages, which are then read by yt-dlp. The cookies are not saved.
    #[arg(long, value_name = "BROWSER", value_parser = parse_browser)]
    pub cookies_from_browser: Option<String>,

    /// Show the available formats without downloading
    #[arg(short, long)]
    pub list: bool,

    /// Maximum number of parallel connections
    ///
    /// okmp4 starts with up to 8 and only opens more while that makes the download
    /// faster. Use 1 for servers that dislike parallel downloads.
    #[arg(short, long, value_name = "N", default_value_t = 16,
          value_parser = clap::value_parser!(u8).range(1..=64))]
    pub connections: u8,

    /// Overwrite the destination if it exists
    #[arg(short, long)]
    pub force: bool,

    /// Do not download ffmpeg, yt-dlp or Deno, nor update yt-dlp
    #[arg(long)]
    pub no_auto_install: bool,

    /// Show nothing but errors and the final path
    #[arg(short, long)]
    pub quiet: bool,
}

fn parse_resolution(text: &str) -> Result<u32, String> {
    let text = text.trim().to_ascii_lowercase();
    match text.as_str() {
        "8k" => return Ok(4320),
        "4k" => return Ok(2160),
        "2k" => return Ok(1440),
        _ => {}
    }
    let digits = text.strip_suffix('p').unwrap_or(&text);
    match digits.parse() {
        Ok(n) if n > 0 => Ok(n),
        _ => Err("expected something like 1080p, 720 or 4k".into()),
    }
}

/// yt-dlp reads the rest: keyring, profile and container.
fn parse_browser(text: &str) -> Result<String, String> {
    const KNOWN: [&str; 9] = [
        "brave", "chrome", "chromium", "edge", "firefox", "opera", "safari", "vivaldi", "whale",
    ];
    let name = text.split(['+', ':']).next().unwrap_or_default();
    if KNOWN.contains(&name.to_ascii_lowercase().as_str()) {
        Ok(text.to_owned())
    } else {
        Err(format!("expected one of: {}", KNOWN.join(", ")))
    }
}

const AFTER_HELP: &str = "\
Interrupted downloads resume by running the same command again.

Streams (HLS and DASH) need ffmpeg. If it is not installed, okmp4 downloads a
copy for itself to ~/.local/share/okmp4 and checks that it is authentic.

Web pages are read with the help of yt-dlp, and YouTube also needs Deno. Both
are handled like ffmpeg. When yt-dlp fails to read a site, okmp4 updates its own
copy to the latest release signed by the yt-dlp project.

The path of the finished file is printed to standard output. Everything else
goes to standard error.

Exit codes:
  0    Success
  1    Local error: files, permissions, disk space
  2    Wrong usage, including invalid links
  3    Network or server error
  4    The link is not something okmp4 can download
  5    The video is protected with DRM
  6    A needed program is missing or could not be verified
  130  Interrupted with Ctrl+C";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definition_is_valid() {
        Args::command().debug_assert();
    }

    #[test]
    fn resolutions() {
        assert_eq!(parse_resolution("1080p"), Ok(1080));
        assert_eq!(parse_resolution("720"), Ok(720));
        assert_eq!(parse_resolution("4K"), Ok(2160));
        assert!(parse_resolution("big").is_err() && parse_resolution("0").is_err());
    }

    #[test]
    fn browsers() {
        assert!(parse_browser("firefox").is_ok());
        assert!(parse_browser("chromium+gnomekeyring:Profile 1").is_ok());
        assert!(parse_browser("netscape").is_err() && parse_browser("").is_err());
    }

    /// Run with `OKMP4_UPDATE_DOCS=1` to regenerate the file.
    #[test]
    fn reference_is_up_to_date() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/cli.md");
        let help = Args::command()
            .term_width(80)
            .render_long_help()
            .to_string();
        let help: Vec<_> = help.lines().map(str::trim_end).collect();
        let expected = format!(
            "<!-- Generated from crates/okmp4-cli/src/args.rs. Do not edit. -->\n\n\
             # Command reference\n\n```text\n{}\n```\n",
            help.join("\n")
        );
        if std::env::var_os("OKMP4_UPDATE_DOCS").is_some() {
            std::fs::write(path, &expected).unwrap();
        }
        let actual = std::fs::read_to_string(path).unwrap_or_default();
        assert!(
            actual == expected,
            "docs/cli.md is outdated. Run: OKMP4_UPDATE_DOCS=1 cargo test -p okmp4"
        );
    }
}
