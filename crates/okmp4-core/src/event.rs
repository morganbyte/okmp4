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
        /// Connections in use.
        connections: usize,
    },
    /// Something unusual that did not stop the download.
    Notice(Notice),
}

/// Unusual situations the engine recovered from.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Notice {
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
