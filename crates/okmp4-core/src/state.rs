//! Files used while a download is in progress, and what is needed to resume.
//!
//! `<name>.okmp4.part` holds the data and `<name>.okmp4.json` says which bytes
//! are missing. The final name only appears once the file is complete.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use reqwest::Url;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::plan::Missing;
use crate::probe::Remote;

const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct State {
    version: u32,
    pub url: String,
    total: u64,
    etag: Option<String>,
    last_modified: Option<String>,
    pub missing: Vec<Missing>,
}

/// How a saved state relates to what the server offers now.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Match {
    Resume,
    /// Same link, but the content changed or cannot be verified.
    Stale,
    OtherLink,
}

impl State {
    pub fn new(source: &Url, remote: &Remote, total: u64) -> Self {
        Self {
            version: VERSION,
            url: public_url(source),
            total,
            etag: remote.etag.clone(),
            last_modified: remote.last_modified.clone(),
            missing: vec![Missing {
                start: 0,
                end: total,
            }],
        }
    }

    /// `fresh` is the state a new download would start with.
    pub fn compare(&self, fresh: &State) -> Match {
        if self.url != fresh.url {
            return Match::OtherLink;
        }
        let verifiable = self.etag.is_some() || self.last_modified.is_some();
        let same = self.version == VERSION
            && self.total == fresh.total
            && self.etag == fresh.etag
            && self.last_modified == fresh.last_modified
            && self
                .missing
                .iter()
                .all(|m| m.start < m.end && m.end <= self.total);
        if verifiable && same {
            Match::Resume
        } else {
            Match::Stale
        }
    }
}

/// The URL without credentials, query or fragment, which may hold secrets.
pub(crate) fn public_url(url: &Url) -> String {
    let mut url = url.clone();
    // These only fail for URLs without a host, which are rejected earlier.
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_query(None);
    url.set_fragment(None);
    url.into()
}

/// Whether two addresses only differ in the server, within the same site.
/// Many sites choose one at random on each visit.
pub(crate) fn is_mirror(a: &str, b: &str) -> bool {
    let (Ok(a), Ok(b)) = (Url::parse(a), Url::parse(b)) else {
        return false;
    };
    let site = |url: &Url| match url.domain() {
        Some(domain) => {
            let labels: Vec<&str> = domain.rsplit('.').take(2).collect();
            Some(labels.join("."))
        }
        None => url.host_str().map(str::to_owned),
    };
    a != b && a.path() == b.path() && site(&a) == site(&b)
}

/// Paths of one download.
#[derive(Debug, Clone)]
pub(crate) struct Files {
    pub target: PathBuf,
    pub part: PathBuf,
    state: PathBuf,
    /// What to call the download when telling about it.
    pub shown: PathBuf,
}

impl Files {
    pub fn new(target: PathBuf) -> Self {
        let with = |suffix: &str| {
            let mut name: OsString = target.clone().into_os_string();
            name.push(suffix);
            PathBuf::from(name)
        };
        Self {
            part: with(".okmp4.part"),
            state: with(".okmp4.json"),
            shown: target.clone(),
            target,
        }
    }

    /// The video that is downloaded to take the sound out of it, for the
    /// download of `target`.
    pub fn video_for(target: &Path) -> Self {
        let mut name = target.as_os_str().to_owned();
        name.push(".okmp4.video");
        Self {
            shown: target.to_owned(),
            ..Self::new(PathBuf::from(name))
        }
    }

    /// Opens the partial file and locks it against other processes.
    pub fn open_part(&self) -> Result<File, Error> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&self.part)
            .map_err(Error::io(&self.part))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(Error::InUse(self.target.clone())),
            Err(TryLockError::Error(e)) => return Err(Error::io(&self.part)(e)),
        }
        // Another process may have finished and renamed the file between our
        // open and our lock. Then this handle is its completed download.
        let ours = file.metadata().map_err(Error::io(&self.part))?.ino();
        match fs::metadata(&self.part) {
            Ok(m) if m.ino() == ours => Ok(file),
            _ => Err(Error::InUse(self.target.clone())),
        }
    }

    /// Where the data of a stream track is kept until everything is joined.
    pub fn track(&self, index: usize) -> PathBuf {
        let mut name = self.target.clone().into_os_string();
        name.push(format!(".okmp4.track{}", index + 1));
        PathBuf::from(name)
    }

    /// The link of the unfinished download, whatever its kind.
    pub fn saved_url(&self) -> Option<String> {
        #[derive(Deserialize)]
        struct Any {
            url: String,
        }
        self.load::<Any>().map(|s| s.url)
    }

    pub fn load<T: DeserializeOwned>(&self) -> Option<T> {
        serde_json::from_slice(&fs::read(&self.state).ok()?).ok()
    }

    /// Replaces the saved state atomically.
    pub fn save<T: Serialize>(&self, state: &T) -> Result<(), Error> {
        let mut tmp = self.state.clone().into_os_string();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        let json = serde_json::to_vec(state).expect("state is always serializable");
        fs::write(&tmp, json).map_err(Error::io(&tmp))?;
        fs::rename(&tmp, &self.state).map_err(Error::io(&self.state))
    }

    pub fn discard_state(&self) -> Result<(), Error> {
        remove(&self.state)
    }

    pub fn discard_part(&self) -> Result<(), Error> {
        remove(&self.part)
    }

    /// Gives the complete file its final name.
    pub fn finish(&self, force: bool) -> Result<(), Error> {
        self.check_target(force)?;
        fs::rename(&self.part, &self.target).map_err(Error::io(&self.target))?;
        self.discard_state()
    }

    pub fn check_target(&self, force: bool) -> Result<(), Error> {
        if !force && fs::symlink_metadata(&self.target).is_ok() {
            return Err(Error::AlreadyExists(self.target.clone()));
        }
        Ok(())
    }
}

fn remove(path: &Path) -> Result<(), Error> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(Error::io(path)(e)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(url: &str, etag: Option<&str>) -> State {
        let url = Url::parse(url).unwrap();
        let remote = Remote {
            url: url.clone(),
            total: Some(10),
            ranges: true,
            etag: etag.map(Into::into),
            last_modified: None,
            name: "a.mp4".into(),
        };
        State::new(&url, &remote, 10)
    }

    #[test]
    fn recognizes_mirrors() {
        let a = "https://ev-h.cdn.io/v/1.mp4";
        assert!(is_mirror(a, "https://hv-h.cdn.io/v/1.mp4"));
        assert!(!is_mirror(a, a));
        assert!(!is_mirror(a, "https://hv-h.cdn.io/v/2.mp4"));
        assert!(!is_mirror(a, "https://ev-h.other.io/v/1.mp4"));
    }

    #[test]
    fn never_stores_secrets() {
        let s = state("https://user:pw@x.io/a.mp4?token=abc#f", None);
        assert_eq!(s.url, "https://x.io/a.mp4");
    }

    #[test]
    fn resumes_only_what_it_can_verify() {
        let a = state("https://x.io/a?sig=1", Some("\"v1\""));
        // A renewed signature is still the same link.
        assert_eq!(
            a.compare(&state("https://x.io/a?sig=2", Some("\"v1\""))),
            Match::Resume
        );
        assert_eq!(
            a.compare(&state("https://x.io/a", Some("\"v2\""))),
            Match::Stale
        );
        assert_eq!(
            a.compare(&state("https://x.io/b", Some("\"v1\""))),
            Match::OtherLink
        );
        let unverifiable = state("https://x.io/a", None);
        assert_eq!(unverifiable.compare(&unverifiable), Match::Stale);
    }

    #[test]
    fn rejects_corrupt_ranges() {
        let good = state("https://x.io/a", Some("\"v1\""));
        let mut bad = good.clone();
        bad.missing = vec![Missing { start: 5, end: 11 }];
        assert_eq!(bad.compare(&good), Match::Stale);
    }

    #[test]
    fn part_file_is_exclusive() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files::new(dir.path().join("a.mp4"));
        let _held = files.open_part().unwrap();
        assert!(matches!(files.open_part(), Err(Error::InUse(_))));
    }
}
