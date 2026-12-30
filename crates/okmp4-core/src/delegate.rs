//! When a site refuses the download of okmp4, yt-dlp does all of it.

use std::ffi::OsString;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use crate::failure::Failure;
use crate::format::{Format, FormatKind, fits_mp4};
use crate::job::{Job, Outcome};
use crate::mux::{Container, Joining};
use crate::name::{stream_name, title_stem};
use crate::state::Files;
use crate::ytdlp::{Extracted, collect, reason};
use crate::{Error, Event, Notice};

const PROGRESS: &str = "download:okmp4 %(progress.downloaded_bytes)s \
                        %(progress.total_bytes,progress.total_bytes_estimate)s";

/// Whether the server turned us down, as opposed to a problem of this computer
/// or of the connection, where trying again later is better.
pub(crate) fn refused(failure: &Failure) -> bool {
    matches!(
        failure,
        Failure::Status(_)
            | Failure::Throttled { .. }
            | Failure::Changed
            | Failure::Fatal(Error::Status { .. } | Error::Unsupported(_) | Error::Changed)
    )
}

/// The formats chosen by okmp4 and, if the site no longer has them, whatever
/// is closest to what was asked.
fn selector(ids: &[&str], audio_only: bool) -> String {
    let fallback = if audio_only { "ba/b" } else { "bv*+ba/b" };
    // Anything else could change the meaning of the expression.
    let plain = |id: &&str| {
        !id.is_empty()
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    if !ids.is_empty() && ids.iter().all(plain) {
        format!("{}/{fallback}", ids.join("+"))
    } else {
        fallback.to_owned()
    }
}

/// `progress` is a line such as `okmp4 1024 NA`.
fn progress(line: &str) -> Option<(u64, Option<u64>)> {
    let mut words = line.strip_prefix("okmp4 ")?.split(' ');
    // Estimates have decimals.
    let number = |w: &str| w.parse::<f64>().ok().map(|n| n as u64);
    let downloaded = number(words.next()?)?;
    Some((downloaded, words.next().and_then(number)))
}

/// The file that yt-dlp leaves when it is done: `video.<extension>`.
fn result_in(dir: &Path) -> Option<PathBuf> {
    fs::read_dir(dir).ok()?.flatten().find_map(|entry| {
        let name = entry.file_name();
        let extension = name.to_str()?.strip_prefix("video.")?;
        let done = !extension.contains('.') && !["part", "ytdl"].contains(&extension);
        done.then(|| entry.path())
    })
}

/// Only our own files, so that nothing else can be lost.
fn clean(dir: &Path) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == "lock" || name.starts_with("video.") {
            let _ = fs::remove_file(entry.path());
        }
    }
    let _ = fs::remove_dir(dir);
}

impl<F: Fn(Event)> Job<'_, F> {
    /// `selected` are the positions in `found` of what okmp4 tried to get.
    pub async fn delegate(
        &self,
        found: &Extracted,
        selected: &[usize],
        cause: Failure,
    ) -> Result<Outcome, Failure> {
        let program = self.extractor_program().await?;
        let Some(program) = program else {
            return Err(cause);
        };
        (self.on_event)(Event::Notice(Notice::Delegated {
            reason: cause.into_error().to_string(),
        }));

        let preferences = self.options.preferences;
        let picked: Vec<&Format> = selected.iter().map(|&i| &found.formats[i]).collect();
        let ids: Vec<&str> = selected.iter().map(|&i| found.ids[i].as_str()).collect();
        let selector = selector(&ids, preferences.audio_only);
        let has_video =
            !preferences.audio_only && picked.iter().any(|f| f.kind != FormatKind::Audio);
        let extension = match (fits_mp4(&picked), has_video) {
            (true, true) => "mp4",
            (true, false) => "m4a",
            (false, true) => "mkv",
            (false, false) => "mka",
        };
        // A single file keeps its own format and needs no ffmpeg.
        let as_is = matches!(selected, [i] if found.files[*i].is_some()
            && found.formats[*i].kind == FormatKind::Complete)
            && !preferences.audio_only;
        let ffmpeg = if as_is {
            None
        } else {
            Some(self.ffmpeg().await?)
        };

        let name = self.link.name.as_deref().map(title_stem);
        let name = name.filter(|n| !n.is_empty());
        let name = name.unwrap_or_else(|| stream_name(&self.link.url));
        let target = self.target(&format!("{name}.{extension}"))?;
        // Another video, or other formats of it, must not continue these files.
        let key = Sha256::digest(format!("{} {selector}", found.identity));
        let key: String = key.iter().take(3).map(|b| format!("{b:02x}")).collect();
        let mut dir = target.clone().into_os_string();
        dir.push(format!(".okmp4.{key}"));
        let dir = PathBuf::from(dir);
        if !as_is {
            Files::new(target.clone()).check_target(self.options.force)?;
        }
        fs::create_dir_all(&dir).map_err(Error::io(&dir))?;
        let lock_path = dir.join("lock");
        let lock = File::create(&lock_path).map_err(Error::io(&lock_path))?;
        if lock.try_lock().is_err() {
            return Err(Error::InUse(target).into());
        }

        let mut args: Vec<OsString> = [
            "--ignore-config",
            "--no-plugin-dirs",
            "--no-playlist",
            "--no-warnings",
            "--no-mtime",
            "--newline",
            "--progress",
            "--socket-timeout",
            "30",
            "--progress-template",
            PROGRESS,
            "--format",
            &selector,
            "--output",
            "video.%(ext)s",
        ]
        .map(OsString::from)
        .into();
        // Only matters if the formats are gone and yt-dlp has to choose.
        let mut order = Vec::new();
        if let Some(max) = preferences.max {
            order.push(format!("res:{max}"));
        }
        if preferences.compat {
            order.push("vcodec:h264,acodec:aac".to_owned());
        }
        if !order.is_empty() {
            args.extend(["--format-sort".into(), order.join(",").into()]);
        }
        let mut home = OsString::from("home:");
        home.push(&dir);
        args.extend(["--paths".into(), home]);
        if let Some(ffmpeg) = &ffmpeg {
            args.extend(["--ffmpeg-location".into(), ffmpeg.into()]);
            if has_video {
                args.extend(["--merge-output-format", extension].map(OsString::from));
            }
        }
        args.extend(self.session_arguments());
        args.extend(self.runtime_arguments().await?);
        args.extend(["--", self.link.url.as_str()].map(OsString::from));
        self.run_downloader(&program, args).await?;

        let produced =
            result_in(&dir).ok_or_else(|| Error::Downloader("it did not leave a video".into()))?;
        let own = produced.extension().and_then(|e| e.to_str());
        let target = if as_is {
            let extension = own.unwrap_or(extension);
            self.target(&format!("{name}.{extension}"))?
        } else {
            target
        };
        let files = Files::new(target);
        files.check_target(self.options.force)?;
        let _part = files.open_part()?;
        let container = Container::for_path(&files.target)
            .or(Container::for_path(Path::new(extension)))
            .unwrap_or(Container::Matroska);
        match &ffmpeg {
            // yt-dlp keeps the format of the site, which may not be the one
            // asked for, or have picture when only sound was wanted.
            Some(ffmpeg) if own != Some(extension) || preferences.audio_only => {
                (self.on_event)(Event::Joining);
                let job = Joining {
                    container,
                    discontinuous: false,
                    audio_only: preferences.audio_only,
                };
                let tracks = std::slice::from_ref(&produced);
                self.mux(ffmpeg, tracks, &files.part, job).await?;
            }
            _ => fs::rename(&produced, &files.part).map_err(Error::io(&files.part))?,
        }
        let size = fs::metadata(&files.part)
            .map_err(Error::io(&files.part))?
            .len();
        files.finish(self.options.force)?;
        // What okmp4 had downloaded on its own is of no use any more.
        for track in 0..2 {
            let _ = fs::remove_file(files.track(track));
        }
        clean(&dir);
        Ok(Outcome {
            path: files.target,
            size,
        })
    }

    async fn run_downloader(&self, program: &Path, args: Vec<OsString>) -> Result<(), Failure> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(Error::io(program))?;
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take();
        let report = async {
            let mut lines = BufReader::new(stdout).split(b'\n');
            while let Ok(Some(line)) = lines.next_segment().await {
                let line = String::from_utf8_lossy(&line);
                if let Some((downloaded, total)) = progress(line.trim_end()) {
                    (self.on_event)(Event::Progress {
                        downloaded,
                        total,
                        connections: 1,
                    });
                }
            }
        };
        let run = async { tokio::join!(report, collect(stderr), child.wait()) };
        let (_, stderr, status) = tokio::select! {
            () = self.cancel.cancelled() => return Err(Error::Cancelled.into()),
            result = run => result,
        };
        if status.map_err(Error::io(program))?.success() {
            return Ok(());
        }
        Err(Error::Downloader(reason(&String::from_utf8_lossy(&stderr))).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_for_the_same_formats_first() {
        assert_eq!(selector(&["137", "140-1"], false), "137+140-1/bv*+ba/b");
        assert_eq!(selector(&["140"], true), "140/ba/b");
        assert_eq!(selector(&["a/b"], false), "bv*+ba/b");
        assert_eq!(selector(&[""], false), "bv*+ba/b");
    }

    #[test]
    fn reads_progress() {
        assert_eq!(progress("okmp4 10 NA"), Some((10, None)));
        assert_eq!(progress("okmp4 10 20.5"), Some((10, Some(20))));
        assert_eq!(progress("[download] 10%"), None);
    }
}
