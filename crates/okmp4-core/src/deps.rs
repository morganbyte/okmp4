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
use crate::{Error, Event};

/// A program that okmp4 can download. The hash is part of okmp4, so a
/// compromised server cannot replace the file. See docs/adr/0006.
struct Release {
    /// Changes with each version, so that updates do not reuse old copies.
    file_name: &'static str,
    /// Compressed with gzip.
    url: &'static str,
    size: u64,
    sha256: &'static str,
}

const FFMPEG: Option<Release> = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some(Release {
        file_name: "ffmpeg-b6.1.1",
        url: "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffmpeg-linux-x64.gz",
        size: 29_354_986,
        sha256: "bfe8a8fc511530457b528c48d77b5737527b504a3797a9bc4866aeca69c2dffa",
    })
} else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
    Some(Release {
        file_name: "ffmpeg-b6.1.1",
        url: "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffmpeg-linux-arm64.gz",
        size: 25_568_691,
        sha256: "754a678672298bc68156adff58aa7385a592c2b30b1d0ae8750c45c915c4bac0",
    })
} else {
    None
};

/// No program is this large once decompressed.
const MAX_SIZE: u64 = 500 * 1024 * 1024;

/// Where okmp4 keeps the programs it downloads.
fn default_dir() -> Option<PathBuf> {
    let data = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(env::home_dir()?.join(".local/share")))?;
    Some(data.join("okmp4/bin"))
}

fn is_executable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn in_path(name: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|p| p.is_absolute() && is_executable(p))
}

impl<F: Fn(Event)> Job<'_, F> {
    /// Prefers the ffmpeg of the system, then our copy, then downloads one.
    pub async fn ffmpeg(&self) -> Result<PathBuf, Failure> {
        const MISSING: Error = Error::MissingProgram("ffmpeg");
        if let Some(path) = in_path("ffmpeg") {
            return Ok(path);
        }
        let release = FFMPEG.ok_or(MISSING)?;
        let dir = self.options.programs_dir.clone().or_else(default_dir);
        let dir = dir.ok_or(MISSING)?;
        let path = dir.join(release.file_name);
        if is_executable(&path) {
            return Ok(path);
        }
        if !self.options.auto_install {
            return Err(MISSING.into());
        }
        let url = Url::parse(release.url).expect("the address is valid");
        (self.on_event)(Event::Installing {
            program: "ffmpeg",
            host: url.host_str().unwrap_or_default().to_owned(),
            size: release.size,
        });
        self.install(&release, &url, &path).await?;
        Ok(path)
    }

    async fn install(&self, release: &Release, url: &Url, path: &Path) -> Result<(), Failure> {
        let data = self.fetch(url, release.size, true).await?.0;
        let expected = release.sha256;
        let path = path.to_owned();
        spawn_blocking(move || unpack(&data, expected, &path))
            .await
            .expect("unpacking does not panic")?;
        Ok(())
    }
}

/// Verifies the data before touching the disk, and only then installs it.
fn unpack(data: &[u8], expected: &str, path: &Path) -> Result<(), Error> {
    let actual: String = Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if actual != expected {
        return Err(Error::BadChecksum("ffmpeg"));
    }
    let dir = path.parent().expect("programs live in a directory");
    fs::create_dir_all(dir).map_err(Error::io(dir))?;
    // Unique, in case two processes install at the same time.
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let result = write_program(data, &tmp).and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(Error::io(path))
}

fn write_program(data: &[u8], path: &Path) -> io::Result<()> {
    let mut file = File::create(path)?;
    let mut input = flate2::read::GzDecoder::new(data).take(MAX_SIZE);
    io::copy(&mut input, &mut file)?;
    file.flush()?;
    file.set_permissions(fs::Permissions::from_mode(0o755))?;
    file.sync_all()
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

        let wrong = unpack(&data, &hash.replace(&hash[..1], "x"), &path);
        assert!(matches!(wrong, Err(Error::BadChecksum(_))));
        assert!(!dir.path().join("bin").exists());

        unpack(&data, &hash, &path).unwrap();
        assert!(is_executable(&path));
        assert_eq!(fs::read(&path).unwrap(), b"#!/bin/sh\n");
        assert_eq!(fs::read_dir(dir.path().join("bin")).unwrap().count(), 1);
    }
}
