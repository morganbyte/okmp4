//! Finds the external programs okmp4 needs, or downloads them.

use std::env;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use reqwest::Url;
use sha2::{Digest, Sha256};
use tokio::task::spawn_blocking;

use crate::failure::Failure;
use crate::job::Job;
use crate::maintenance::Installed;
use crate::{Error, Event};

/// How a program is published.
#[derive(Clone, Copy)]
enum Packing {
    Plain,
    Gzip,
    /// The only file of a zip archive, with the name of the program.
    Zip,
}

/// A program that okmp4 can download. The hash is part of okmp4, so a
/// compromised server cannot replace the file. See docs/adr/0006.
struct Release {
    name: &'static str,
    packing: Packing,
    /// Changes with each version, so that updates do not reuse old copies.
    file_name: &'static str,
    url: &'static str,
    size: u64,
    sha256: &'static str,
}

const FFMPEG: Option<Release> = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some(Release {
        name: "ffmpeg",
        packing: Packing::Gzip,
        file_name: "ffmpeg-b6.1.1",
        url: "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffmpeg-linux-x64.gz",
        size: 29_354_986,
        sha256: "bfe8a8fc511530457b528c48d77b5737527b504a3797a9bc4866aeca69c2dffa",
    })
} else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
    Some(Release {
        name: "ffmpeg",
        packing: Packing::Gzip,
        file_name: "ffmpeg-b6.1.1",
        url: "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffmpeg-linux-arm64.gz",
        size: 25_568_691,
        sha256: "754a678672298bc68156adff58aa7385a592c2b30b1d0ae8750c45c915c4bac0",
    })
} else {
    None
};

const YTDLP: Option<Release> = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some(Release {
        name: "yt-dlp",
        packing: Packing::Plain,
        file_name: "yt-dlp-2026.12.12",
        url: "https://github.com/yt-dlp/yt-dlp/releases/download/2026.12.12/yt-dlp_linux",
        size: 41_443_808,
        sha256: "57fb976d662123be366065e364f0f4a8924007c2988c7b1ca3b309201333cc7a",
    })
} else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
    Some(Release {
        name: "yt-dlp",
        packing: Packing::Plain,
        file_name: "yt-dlp-2026.12.12",
        url: "https://github.com/yt-dlp/yt-dlp/releases/download/2026.12.12/yt-dlp_linux_aarch64",
        size: 40_853_744,
        sha256: "13bfe554bc33a4c476a57f95484ddc3003a67d57381002ce2193005b84cbb81a",
    })
} else {
    None
};

const DENO: Option<Release> = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some(Release {
        name: "deno",
        packing: Packing::Zip,
        file_name: "deno-2.9.10",
        url: "https://github.com/denoland/deno/releases/download/v2.9.10/deno-x86_64-unknown-linux-gnu.zip",
        size: 43_006_120,
        sha256: "8ce63c0f2940d01c56d01c24669876398f2308ace98791f0648e882e09cb2b63",
    })
} else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
    Some(Release {
        name: "deno",
        packing: Packing::Zip,
        file_name: "deno-2.9.10",
        url: "https://github.com/denoland/deno/releases/download/v2.9.10/deno-aarch64-unknown-linux-gnu.zip",
        size: 40_843_093,
        sha256: "1bd35139f9c0834e9b79d251584109cbe645954262f6378de313dae527d98e2c",
    })
} else {
    None
};

/// No program is this large once decompressed.
const MAX_SIZE: u64 = 500 * 1024 * 1024;

/// Where okmp4 keeps the programs it downloads.
pub(crate) fn default_dir() -> Option<PathBuf> {
    let data = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(env::home_dir()?.join(".local/share")))?;
    Some(data.join("okmp4/bin"))
}

fn is_executable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

pub(crate) fn in_path(name: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|p| p.is_absolute() && is_executable(p))
}

/// Where the program that okmp4 would use is, without downloading anything.
pub(crate) fn find(name: &str, dir: Option<&Path>) -> Installed {
    if let Some(path) = in_path(name) {
        return Installed::System(path);
    }
    let release = match name {
        "ffmpeg" => FFMPEG,
        "yt-dlp" => YTDLP,
        _ => DENO,
    };
    let Some((release, dir)) = release.zip(dir) else {
        return Installed::Unavailable;
    };
    let own = if name == "yt-dlp" {
        newest_ytdlp(dir)
    } else {
        Some(dir.join(release.file_name)).filter(|p| is_executable(p))
    };
    own.map_or(Installed::Missing, Installed::Own)
}

/// The newest copy of yt-dlp that is not older than the one of okmp4.
fn newest_ytdlp(dir: &Path) -> Option<PathBuf> {
    let pinned = YTDLP.and_then(|r| version_of(Path::new(r.file_name)));
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| Some((version_of(&e.path())?, e.path())))
        .filter(|(v, path)| Some(v) >= pinned.as_ref() && is_executable(path))
        .max()
        .map(|(_, path)| path)
}

impl<F: Fn(Event)> Job<'_, F> {
    pub async fn ffmpeg(&self) -> Result<PathBuf, Failure> {
        self.program("ffmpeg", FFMPEG).await
    }

    /// Our copy of yt-dlp: the newest that was installed or updated, or else
    /// the version that comes with okmp4.
    pub async fn own_ytdlp(&self) -> Result<PathBuf, Failure> {
        match self.programs_dir().and_then(|dir| newest_ytdlp(&dir)) {
            Some(path) => Ok(path),
            None => self.copy("yt-dlp", YTDLP).await,
        }
    }

    pub fn programs_dir(&self) -> Option<PathBuf> {
        self.options.programs_dir.clone().or_else(default_dir)
    }

    pub async fn deno(&self) -> Result<PathBuf, Failure> {
        self.program("deno", DENO).await
    }

    /// Prefers the program of the system, then our copy, then downloads one.
    async fn program(
        &self,
        name: &'static str,
        release: Option<Release>,
    ) -> Result<PathBuf, Failure> {
        match in_path(name) {
            Some(path) => Ok(path),
            None => self.copy(name, release).await,
        }
    }

    /// Our copy of a program, downloading it if it is not there.
    async fn copy(&self, name: &'static str, release: Option<Release>) -> Result<PathBuf, Failure> {
        let missing = || Error::MissingProgram(name);
        let release = release.ok_or_else(missing)?;
        let path = self
            .programs_dir()
            .ok_or_else(missing)?
            .join(release.file_name);
        if is_executable(&path) {
            return Ok(path);
        }
        if !self.options.auto_install {
            return Err(missing().into());
        }
        let url = Url::parse(release.url).expect("the address is valid");
        (self.on_event)(Event::Installing {
            program: release.name,
            host: url.host_str().unwrap_or_default().to_owned(),
            size: release.size,
        });
        self.install(&release, &url, &path).await?;
        Ok(path)
    }

    async fn install(&self, release: &Release, url: &Url, path: &Path) -> Result<(), Failure> {
        let data = self.fetch(url, release.size, true).await?.0;
        let (name, packing, expected) = (release.name, release.packing, release.sha256);
        let path = path.to_owned();
        spawn_blocking(move || unpack(&data, name, packing, expected, &path))
            .await
            .expect("unpacking does not panic")?;
        Ok(())
    }
}

/// A version of yt-dlp, which is a date: 2026.12.12.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Version(Vec<u32>);

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let parts: Vec<u32> = text
            .split('.')
            .map(|p| p.parse().ok())
            .collect::<Option<_>>()?;
        (parts.len() >= 3).then_some(Self(parts))
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Months and days have two digits.
        let parts: Vec<String> = self.0.iter().map(|p| format!("{p:02}")).collect();
        f.write_str(&parts.join("."))
    }
}

/// The version of one of our copies of yt-dlp, from its name.
pub(crate) fn version_of(path: &Path) -> Option<Version> {
    let name = path.file_name()?.to_str()?;
    Version::parse(name.strip_prefix("yt-dlp-")?)
}

pub(crate) fn write_executable(data: &[u8], path: &Path) -> io::Result<()> {
    write_program(data, "", Packing::Plain, path)
}

/// Verifies the data before touching the disk, and only then installs it.
fn unpack(
    data: &[u8],
    name: &'static str,
    packing: Packing,
    expected: &str,
    path: &Path,
) -> Result<(), Error> {
    let actual: String = Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if actual != expected {
        return Err(Error::BadChecksum(name));
    }
    let dir = path.parent().expect("programs live in a directory");
    fs::create_dir_all(dir).map_err(Error::io(dir))?;
    // Unique, in case two processes install at the same time.
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let result = write_program(data, name, packing, &tmp).and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(Error::io(path))
}

fn write_program(data: &[u8], name: &str, packing: Packing, path: &Path) -> io::Result<()> {
    let mut file = File::create(path)?;
    match packing {
        Packing::Plain => copy(data, &mut file)?,
        Packing::Gzip => copy(flate2::read::GzDecoder::new(data), &mut file)?,
        Packing::Zip => {
            let mut archive = zip::ZipArchive::new(io::Cursor::new(data))?;
            copy(archive.by_name(name)?, &mut file)?;
        }
    }
    file.flush()?;
    file.set_permissions(fs::Permissions::from_mode(0o755))?;
    file.sync_all()
}

fn copy(input: impl Read, output: &mut File) -> io::Result<()> {
    io::copy(&mut input.take(MAX_SIZE), output).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    #[test]
    fn installs_only_what_matches_the_hash() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bin/tool-1.0");
        let data = gzip(b"#!/bin/sh\n");
        let hash: String = Sha256::digest(&data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();

        let wrong = unpack(
            &data,
            "tool",
            Packing::Gzip,
            &hash.replace(&hash[..1], "x"),
            &path,
        );
        assert!(matches!(wrong, Err(Error::BadChecksum(_))));
        assert!(!dir.path().join("bin").exists());

        unpack(&data, "tool", Packing::Gzip, &hash, &path).unwrap();
        assert!(is_executable(&path));
        assert_eq!(fs::read(&path).unwrap(), b"#!/bin/sh\n");
        assert_eq!(fs::read_dir(dir.path().join("bin")).unwrap().count(), 1);
    }
}
