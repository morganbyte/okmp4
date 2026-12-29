//! Joins tracks into the final file with ffmpeg, without re-encoding.

use std::ffi::OsString;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::process::Command;

use crate::failure::Failure;
use crate::job::Job;
use crate::sniff::{Kind, SNIFF_LEN, sniff};
use crate::{Error, Event};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Container {
    Mp4,
    Matroska,
    Webm,
}

impl Container {
    /// Accepts a path or a bare extension.
    pub fn for_path(path: &Path) -> Option<Self> {
        let extension = path.extension().unwrap_or(path.as_os_str());
        match extension.to_str()?.to_ascii_lowercase().as_str() {
            "mp4" | "m4v" | "m4a" | "mov" => Some(Container::Mp4),
            "mkv" | "mka" => Some(Container::Matroska),
            "webm" => Some(Container::Webm),
            _ => None,
        }
    }

    fn format(self) -> &'static str {
        match self {
            Container::Mp4 => "mp4",
            Container::Matroska => "matroska",
            Container::Webm => "webm",
        }
    }
}

/// How to join the tracks.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Joining {
    pub container: Container,
    /// Timestamps may jump.
    pub discontinuous: bool,
    /// Drop the picture if there is one.
    pub audio_only: bool,
}

/// The ffmpeg input format of a track. Stating it keeps ffmpeg from guessing,
/// so hostile data cannot choose one of its many obscure parsers.
fn input_format(path: &Path) -> Result<&'static str, Error> {
    let mut head = Vec::new();
    File::open(path)
        .and_then(|f| f.take(SNIFF_LEN as u64).read_to_end(&mut head))
        .map_err(Error::io(path))?;
    let raw_audio = match head.as_slice() {
        [0xFF, b, ..] if b & 0xF6 == 0xF0 => Some("aac"),
        [0xFF, b, ..] if b & 0xE0 == 0xE0 => Some("mp3"),
        [0x0B, 0x77, _, _, _, b, ..] if b >> 3 > 10 => Some("eac3"),
        [0x0B, 0x77, ..] => Some("ac3"),
        _ => None,
    };
    if let Some(format) = raw_audio {
        return Ok(format);
    }
    let fragment = [b"styp", b"moof", b"sidx"];
    if head
        .get(4..8)
        .is_some_and(|t| fragment.iter().any(|f| t == *f))
    {
        return Ok("mov");
    }
    match sniff(&head, None) {
        Kind::Media("mp4" | "mov" | "m4a" | "3gp") => Ok("mov"),
        Kind::Media("ts") => Ok("mpegts"),
        Kind::Media("webm" | "mkv") => Ok("matroska"),
        _ => Err(Error::Unsupported("the stream uses an unknown format")),
    }
}

fn arguments(tracks: &[(PathBuf, &'static str)], output: &Path, job: Joining) -> Vec<OsString> {
    // The prefix stops names such as "a:b" from being taken as protocols.
    let file = |path: &Path| {
        let mut name = OsString::from("file:");
        name.push(path);
        name
    };
    let mut args = Vec::new();
    let add = |args: &mut Vec<OsString>, list: &[&str]| {
        args.extend(list.iter().map(OsString::from));
    };
    add(
        &mut args,
        &["-nostdin", "-hide_banner", "-v", "error", "-y"],
    );
    for (path, format) in tracks {
        add(
            &mut args,
            &["-protocol_whitelist", "file", "-f", format, "-i"],
        );
        args.push(file(path));
    }
    if tracks.len() == 2 {
        add(&mut args, &["-map", "0:v:0", "-map", "1:a:0"]);
        // Tracks may start at slightly different times. Keeping their
        // timestamps keeps them in sync, as long as both count from the same
        // origin. ffmpeg cannot repair jumps in this mode.
        let same_clock = tracks[0].1 == tracks[1].1 && matches!(tracks[0].1, "mov" | "mpegts");
        if same_clock && !job.discontinuous {
            add(&mut args, &["-copyts", "-avoid_negative_ts", "make_zero"]);
        }
    } else if job.audio_only {
        add(&mut args, &["-map", "0:a:0"]);
    } else {
        add(&mut args, &["-map", "0:v:0?", "-map", "0:a:0?"]);
    }
    add(&mut args, &["-c", "copy", "-f", job.container.format()]);
    args.push(file(output));
    args
}

impl<F: Fn(Event)> Job<'_, F> {
    pub async fn mux(
        &self,
        ffmpeg: &Path,
        tracks: &[PathBuf],
        output: &Path,
        job: Joining,
    ) -> Result<(), Failure> {
        let mut inputs = Vec::new();
        for path in tracks {
            inputs.push((path.clone(), input_format(path)?));
        }
        let run = Command::new(ffmpeg)
            .args(arguments(&inputs, output, job))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .kill_on_drop(true)
            .output();
        let result = tokio::select! {
            () = self.cancel.cancelled() => return Err(Error::Cancelled.into()),
            result = run => result.map_err(Error::io(ffmpeg))?,
        };
        if !result.status.success() {
            let text = String::from_utf8_lossy(&result.stderr);
            let last = text.lines().rfind(|l| !l.trim().is_empty());
            let reason = last.unwrap_or("unknown error").trim();
            let clean = reason.chars().filter(|c| !c.is_control()).collect();
            return Err(Error::Joining(clean).into());
        }
        Ok(())
    }
}
