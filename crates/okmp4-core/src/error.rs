use std::path::PathBuf;

/// Why a download could not be completed.
///
/// Messages never contain the full URL, because query strings often carry
/// access tokens.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The text given is not an HTTP or HTTPS URL.
    #[error("not a valid http(s) link: {0}")]
    InvalidUrl(String),
    /// The server answered with an error status.
    #[error("the server answered {status}")]
    Status {
        /// HTTP status code.
        status: u16,
    },
    /// The connection failed, timed out or was cut.
    #[error("network error: {0}")]
    Network(String),
    /// The link is reachable but is not something this version can download.
    #[error("{0}")]
    Unsupported(&'static str),
    /// yt-dlp knows the site but could not read it.
    #[error("yt-dlp could not read this site: {0}")]
    Extraction(String),
    /// The site refused the download, and yt-dlp could not do it either.
    #[error("the site refused the download, and yt-dlp could not do it either: {0}")]
    Downloader(String),
    /// The video is encrypted with DRM.
    #[error("this video is protected with DRM, which okmp4 does not support")]
    Drm,
    /// A program is needed, and installing it is not possible or not allowed.
    #[error("{0} is needed to download this video, and it is not installed")]
    MissingProgram(&'static str),
    /// A downloaded program is not the expected one. It was not installed.
    #[error("the downloaded {0} does not match its checksum, so it was discarded")]
    BadChecksum(&'static str),
    /// A new release is not signed by who it should be. It was not installed.
    #[error("the new {0} is not signed by its authors, so it was discarded")]
    BadSignature(&'static str),
    /// A new release does not run on this system. It was not installed.
    #[error("the new {0} does not run here, so it was discarded")]
    BrokenProgram(&'static str),
    /// ffmpeg could not produce the final file.
    #[error("ffmpeg could not join the video: {0}")]
    Joining(String),
    /// The destination already exists and overwriting was not requested.
    #[error("{} already exists", .0.display())]
    AlreadyExists(PathBuf),
    /// Another process is downloading to the same destination.
    #[error("{} is already being downloaded", .0.display())]
    InUse(PathBuf),
    /// A partial download of a different file occupies the destination.
    #[error("{} has an unfinished download from another link", .0.display())]
    PartialConflict(PathBuf),
    /// Reading or writing local files failed.
    #[error("{}: {source}", path.display())]
    Io {
        /// File being accessed.
        path: PathBuf,
        /// Underlying error.
        source: std::io::Error,
    },
    /// The remote file changed repeatedly while it was being downloaded.
    #[error("the remote file keeps changing")]
    Changed,
    /// The caller cancelled the download.
    #[error("cancelled")]
    Cancelled,
}

impl Error {
    pub(crate) fn io(path: &std::path::Path) -> impl FnOnce(std::io::Error) -> Self + '_ {
        move |source| Error::Io {
            path: path.to_owned(),
            source,
        }
    }
}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        // reqwest's own message is generic; the useful part is the last cause.
        let e = e.without_url();
        let mut cause: &dyn std::error::Error = &e;
        while let Some(next) = cause.source() {
            cause = next;
        }
        Error::Network(cause.to_string())
    }
}
