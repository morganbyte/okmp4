//! Downloads a stream: choose a format, fetch its pieces and join them.

use std::fs;
use std::path::{Path, PathBuf};

use reqwest::Url;

use crate::failure::Failure;
use crate::format::{Format, FormatKind, Source, fits_mp4, select};
use crate::job::{Job, Outcome};
use crate::mux::{Container, Joining};
use crate::state::Files;
use crate::{Error, Event, dash, hls};

/// More than a day of video in segments of half a second.
pub(crate) const MAX_SEGMENTS: usize = 200_000;
/// Manifests are text. The largest real ones have a few megabytes.
const MAX_MANIFEST: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Protocol {
    Hls,
    Dash,
}

/// Resolves a link found in a manifest. Only the web is reachable from there:
/// otherwise a manifest could read local files.
pub(crate) fn resolve(base: &Url, link: &str) -> Result<Url, Error> {
    base.join(link)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .ok_or(Error::Unsupported("the stream contains an invalid link"))
}

/// A format ready to be downloaded.
pub(crate) struct Chosen {
    pub track: crate::format::Track,
    pub bitrate: Option<u64>,
}

impl<F: Fn(Event)> Job<'_, F> {
    pub async fn formats(&self, url: &Url, protocol: Protocol) -> Result<Vec<Format>, Failure> {
        let (text, base) = self.fetch(url, MAX_MANIFEST, false).await?;
        Ok(match protocol {
            Protocol::Hls => hls::formats(&text, &base)?,
            Protocol::Dash => dash::formats(&text, &base)?,
        })
    }

    /// `name` has no extension, since it depends on the format.
    pub async fn stream(
        &self,
        url: &Url,
        protocol: Protocol,
        name: &str,
    ) -> Result<Outcome, Failure> {
        let formats = self.formats(url, protocol).await?;
        self.download_formats(formats, name).await
    }

    pub async fn download_formats(
        &self,
        formats: Vec<Format>,
        name: &str,
    ) -> Result<Outcome, Failure> {
        let picked: Vec<&Format> = select(&formats, self.options.preferences)?
            .into_iter()
            .map(|i| &formats[i])
            .collect();

        let audio_only = self.options.preferences.audio_only;
        let has_video = !audio_only && picked.iter().any(|f| f.kind != FormatKind::Audio);
        let extension = match (fits_mp4(&picked), has_video) {
            (true, true) => "mp4",
            (true, false) => "m4a",
            (false, true) => "mkv",
            (false, false) => "mka",
        };
        let files = Files::new(self.target(&format!("{name}.{extension}"))?);
        files.check_target(self.options.force)?;
        self.check_server(&files)?;
        let container = Container::for_path(&files.target)
            .or(Container::for_path(Path::new(extension)))
            .unwrap_or(Container::Matroska);

        // Before anything else, to fail early and leave nothing behind.
        let ffmpeg = self.ffmpeg().await?;

        let mut chosen = Vec::new();
        for format in &picked {
            let track = match &format.source {
                Source::Track(track) => track.clone(),
                Source::Playlist(url) => {
                    let (text, base) = self.fetch(url, MAX_MANIFEST, false).await?;
                    hls::track(&text, &base)?
                }
            };
            chosen.push(Chosen {
                track: self.split_single_file(track).await?,
                bitrate: format.bitrate,
            });
        }

        // Held until the end, so that no other process uses the same files.
        let _lock = files.open_part()?;
        let tracks = self.segments(&chosen, &files).await?;
        (self.on_event)(Event::Joining);
        let discontinuous = chosen.iter().any(|c| c.track.discontinuous);
        let job = Joining {
            container,
            discontinuous,
            audio_only,
        };
        self.mux(&ffmpeg, &tracks, &files.part, job).await?;

        let size = fs::metadata(&files.part)
            .map_err(Error::io(&files.part))?
            .len();
        files.finish(self.options.force)?;
        remove_tracks(&tracks);
        Ok(Outcome {
            path: files.target,
            size,
        })
    }
}

/// The video is complete by now, so a leftover file is not worth an error.
fn remove_tracks(tracks: &[PathBuf]) {
    for track in tracks {
        let _ = fs::remove_file(track);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifests_only_reach_the_web() {
        let base = Url::parse("https://x.io/a/b.mpd").unwrap();
        assert_eq!(resolve(&base, "c.mp4").unwrap().path(), "/a/c.mp4");
        assert!(resolve(&base, "file:///etc/passwd").is_err());
        assert!(resolve(&base, "skd://key").is_err());
    }
}
