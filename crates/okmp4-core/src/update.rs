//! Brings our copy of yt-dlp up to date when it stops reading a site. A release
//! is only installed if the yt-dlp project signed it. See docs/adr/0011.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use pgp::composed::{Deserializable, DetachedSignature, SignedPublicKey};
use reqwest::Url;
use sha2::{Digest, Sha256};
use tokio::process::Command;
use tokio::time::{sleep, timeout};

use crate::deps::{Version, version_of, write_executable};
use crate::failure::Failure;
use crate::job::Job;
use crate::ytdlp::SiteExtractor;
use crate::{Error, Event, Notice};

/// Where new versions of yt-dlp come from, and who must have signed them.
#[derive(Debug, Clone)]
pub struct Releases {
    /// Address of the files of the latest release. Ends in `/`.
    pub url: String,
    /// Armored OpenPGP public key that signs the list of checksums.
    pub key: String,
}

impl Default for Releases {
    fn default() -> Self {
        Self {
            url: "https://github.com/yt-dlp/yt-dlp/releases/latest/download/".into(),
            // Fingerprint AC0C BBE6 848D 6A87 3464 AF4E 57CF 6593 3B5A 7581.
            key: include_str!("yt-dlp.asc").into(),
        }
    }
}

const ASSET: &str = if cfg!(target_arch = "aarch64") {
    "yt-dlp_linux_aarch64"
} else {
    "yt-dlp_linux"
};
const SUMS: &str = "SHA2-256SUMS";
/// Far more than the list of checksums and its signature need.
const MAX_LIST: u64 = 64 * 1024;
const MAX_PROGRAM: u64 = 200 * 1024 * 1024;

fn hex(data: &[u8]) -> String {
    let hash = Sha256::digest(data);
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// The checksum of `name` in a list such as that of `sha256sum`, but only if
/// the list is signed with the key.
fn signed_checksum<'a>(
    list: &'a [u8],
    signature: &[u8],
    key: &str,
    name: &str,
) -> Result<&'a str, Error> {
    let bad = || Error::BadSignature("yt-dlp");
    let (key, _) = SignedPublicKey::from_string(key).map_err(|_| bad())?;
    let signature = DetachedSignature::from_bytes(signature).map_err(|_| bad())?;
    signature
        .verify(&key.primary_key, list)
        .map_err(|_| bad())?;
    let list = std::str::from_utf8(list).map_err(|_| bad())?;
    list.lines()
        .filter_map(|line| line.split_once("  "))
        .find_map(|(sum, file)| (file == name).then_some(sum))
        .ok_or_else(bad)
}

/// Runs a verified program to learn its version.
async fn version_run(program: &Path) -> Option<Version> {
    let run = async {
        let mut command = Command::new(program);
        command
            .arg("--version")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        // A program that was just written cannot run while another process,
        // started meanwhile, still holds it open for writing.
        for _ in 0..50 {
            match command.output().await {
                Err(e) if e.kind() == ErrorKind::ExecutableFileBusy => {
                    sleep(Duration::from_millis(20)).await;
                }
                output => return output,
            }
        }
        command.output().await
    };
    let output = timeout(Duration::from_secs(60), run).await;
    let output = output.ok()?.ok().filter(|o| o.status.success())?;
    Version::parse(String::from_utf8_lossy(&output.stdout).trim())
}

impl<F: Fn(Event)> Job<'_, F> {
    /// A newer yt-dlp than `current`, if `current` is our own copy and there is
    /// one. Failing to update is reported, but is not an error of its own: the
    /// failure that led here says more.
    pub async fn update_ytdlp(&self, current: &Path) -> Result<Option<PathBuf>, Failure> {
        let releases = match &self.options.site_extractor {
            SiteExtractor::Auto => Releases::default(),
            SiteExtractor::Managed(releases) => releases.clone(),
            SiteExtractor::Program(_) | SiteExtractor::Off => return Ok(None),
        };
        let Some(version) = version_of(current) else {
            return Ok(None);
        };
        if !self.options.auto_install || current.parent() != self.programs_dir().as_deref() {
            return Ok(None);
        }
        match self.install_newer(&releases, current, version).await {
            Err(Failure::Fatal(Error::Cancelled)) => Err(Error::Cancelled.into()),
            Err(failure) => {
                (self.on_event)(Event::Notice(Notice::UpdateFailed {
                    reason: failure.into_error().to_string(),
                }));
                Ok(None)
            }
            Ok(newer) => Ok(newer),
        }
    }

    pub async fn install_newer(
        &self,
        releases: &Releases,
        current: &Path,
        version: Version,
    ) -> Result<Option<PathBuf>, Failure> {
        let base = Url::parse(&releases.url).map_err(|e| Error::InvalidUrl(e.to_string()))?;
        let file = async |name: &str, limit| {
            let url = base.join(name).expect("a plain name");
            self.fetch(&url, limit, false).await.map(|(data, _)| data)
        };
        let list = file(SUMS, MAX_LIST).await?;
        let signature = file(&format!("{SUMS}.sig"), MAX_LIST).await?;
        let expected = signed_checksum(&list, &signature, &releases.key, ASSET)?;
        if hex(&fs::read(current).map_err(Error::io(current))?) == expected {
            return Ok(None);
        }
        (self.on_event)(Event::Notice(Notice::Updating));
        let data = file(ASSET, MAX_PROGRAM).await?;
        if hex(&data) != expected {
            return Err(Error::BadChecksum("yt-dlp").into());
        }

        let dir = current.parent().expect("programs live in a directory");
        let tmp = dir.join(format!("yt-dlp-new{}", std::process::id()));
        write_executable(&data, &tmp).map_err(Error::io(&tmp))?;
        let reported = version_run(&tmp).await;
        // An old release is also signed, so being signed is not enough.
        let Some(newer) = reported.clone().filter(|v| *v > version) else {
            let _ = fs::remove_file(&tmp);
            return match reported {
                Some(_) => Ok(None),
                None => Err(Error::BrokenProgram("yt-dlp").into()),
            };
        };
        let path = dir.join(format!("yt-dlp-{newer}"));
        fs::rename(&tmp, &path).map_err(Error::io(&path))?;
        let _ = fs::remove_file(current);
        Ok(Some(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_key_reads() {
        let (key, _) = SignedPublicKey::from_string(&Releases::default().key).unwrap();
        key.verify_bindings().unwrap();
    }
}
