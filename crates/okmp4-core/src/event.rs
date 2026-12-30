use std::path::PathBuf;
use std::time::Duration;

/// Something the caller may want to show.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Event {
    /// The file was identified and the transfer is about to start.
    Started {
        /// Final path of the file.
        path: PathBuf,
        /// Size in bytes, when the server reports it.
        total: Option<u64>,
        /// Bytes already on disk from a previous run.
        resumed: u64,
        /// Whether the server allows parallel, resumable transfers.
        ranges: bool,
    },
    /// Periodic progress.
    Progress {
        /// Bytes written so far, including resumed ones.
        downloaded: u64,
        /// Size in bytes. For streams it is an estimate that keeps changing.
        total: Option<u64>,
        /// Connections in use.
        connections: usize,
    },
    /// A program is missing and its download begins, followed by `Progress`.
    Installing {
        /// Name of the program.
        program: &'static str,
        /// Where it comes from.
        host: String,
        /// Size of the download in bytes.
        size: u64,
    },
    /// yt-dlp is being asked where the video is, which takes a few seconds.
    Extracting,
    /// The pieces are complete and the final file is being written.
    Joining,
    /// Something unusual that did not stop the download.
    Notice(Notice),
}

/// Unusual situations the engine recovered from.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Notice {
    /// A newer yt-dlp is being downloaded, to try the site again.
    Updating,
    /// There may be a newer yt-dlp, but it could not be installed.
    UpdateFailed {
        /// What went wrong.
        reason: String,
    },
    /// The site refused the download of okmp4, so yt-dlp does it. Progress
    /// starts again for each file that it downloads.
    Delegated {
        /// What the site did.
        reason: String,
    },
    /// Progress was discarded because the remote file is not the same any more,
    /// or because the server gives no way to check that it is.
    Restarted,
    /// A connection failed and will be retried after the delay.
    Retrying {
        /// Time until the next attempt.
        delay: Duration,
        /// What failed.
        reason: String,
    },
}
