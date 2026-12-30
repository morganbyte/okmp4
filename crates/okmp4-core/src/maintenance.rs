//! The programs okmp4 relies on: what there is, and bringing our copies up to
//! date.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::deps::{self, version_of};
use crate::job::Job;
use crate::update::Releases;
use crate::ytdlp::SiteExtractor;
use crate::{Error, Event, Options, VideoLink};

/// Where a program that okmp4 uses comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Installed {
    /// Found in `PATH`, and managed by its owner.
    System(PathBuf),
    /// Downloaded by okmp4.
    Own(PathBuf),
    /// Not there yet. okmp4 can download it when it is needed.
    Missing,
    /// Not there, and there is no download for this kind of computer.
    Unavailable,
}

/// The state of one program.
#[derive(Debug, Clone)]
pub struct Program {
    /// Name of the command.
    pub name: &'static str,
    /// What okmp4 needs it for.
    pub purpose: &'static str,
    /// Where it is.
    pub installed: Installed,
    /// What it says about itself. `None` if it is missing or does not run.
    pub version: Option<String>,
}

/// What [`update`] did with yt-dlp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Updated {
    /// A newer version was installed.
    To(String),
    /// Our copy was already the latest.
    Current(String),
    /// okmp4 uses the one in `PATH`, which it never touches.
    System(PathBuf),
}

/// The first version number that the program prints about itself.
async fn version(name: &str, path: &Path) -> Option<String> {
    let option = if name == "ffmpeg" {
        "-version"
    } else {
        "--version"
    };
    let run = Command::new(path)
        .arg(option)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(Duration::from_secs(60), run).await;
    let output = output.ok()?.ok().filter(|o| o.status.success())?;
    let text = String::from_utf8_lossy(&output.stdout);
    let word = text.lines().next()?.split_whitespace().find(|w| {
        w.trim_start_matches('n')
            .starts_with(|c: char| c.is_ascii_digit())
    })?;
    Some(word.chars().filter(|c| !c.is_control()).collect())
}

/// Tells which programs are there. It downloads nothing.
pub async fn inspect(options: &Options) -> Vec<Program> {
    let dir = options.programs_dir.clone().or_else(deps::default_dir);
    let mut programs = Vec::new();
    for (name, purpose) in [
        ("ffmpeg", "streams, and joining picture and sound"),
        ("yt-dlp", "web pages"),
        ("deno", "YouTube"),
    ] {
        let installed = deps::find(name, dir.as_deref());
        let version = match &installed {
            Installed::System(path) | Installed::Own(path) => version(name, path).await,
            Installed::Missing | Installed::Unavailable => None,
        };
        programs.push(Program {
            name,
            purpose,
            installed,
            version,
        });
    }
    programs
}

/// Brings our copy of yt-dlp up to the latest release signed by its authors,
/// installing it first if there is none. ffmpeg and Deno stay at the version
/// that this okmp4 was released with.
///
/// # Errors
///
/// See [`Error`].
pub async fn update(
    options: &Options,
    cancel: &CancellationToken,
    on_event: impl Fn(Event),
) -> Result<Updated, Error> {
    // The job needs a link, although updating has nothing to do with one.
    let link: VideoLink = "https://github.com/".parse()?;
    let job = Job::new(&link, options, cancel, &on_event)?;
    let releases = match &options.site_extractor {
        SiteExtractor::Managed(releases) => releases.clone(),
        other => {
            if let SiteExtractor::Program(path) = other {
                return Ok(Updated::System(path.clone()));
            }
            if let Some(path) = deps::in_path("yt-dlp") {
                return Ok(Updated::System(path));
            }
            Releases::default()
        }
    };
    let updated = async {
        let current = job.own_ytdlp().await?;
        let Some(version) = version_of(&current) else {
            return Err(Error::MissingProgram("yt-dlp").into());
        };
        Ok(
            match job
                .install_newer(&releases, &current, version.clone())
                .await?
            {
                Some(newer) => Updated::To(version_of(&newer).unwrap_or(version).to_string()),
                None => Updated::Current(version.to_string()),
            },
        )
    };
    updated.await.map_err(crate::failure::Failure::into_error)
}
