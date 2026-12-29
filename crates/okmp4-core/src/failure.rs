//! Why transfers fail and how attempts are spaced out.

use std::time::{Duration, SystemTime};

use reqwest::StatusCode;
use reqwest::header::{self, HeaderMap};

use crate::{Error, Options};

const MAX_DELAY: Duration = Duration::from_secs(60);

/// Why a transfer stopped, and therefore what to do next.
#[derive(Debug)]
pub(crate) enum Failure {
    /// The server asked us to slow down.
    Throttled {
        status: u16,
        after: Option<Duration>,
    },
    Status(u16),
    Network(String),
    Changed,
    /// There is an unfinished download of this video from another server, at
    /// the address given.
    Elsewhere(String),
    Fatal(Error),
}

impl Failure {
    pub fn from_status(status: StatusCode, headers: &HeaderMap) -> Self {
        match status {
            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => Failure::Throttled {
                status: status.as_u16(),
                after: retry_after(headers),
            },
            _ => Failure::Status(status.as_u16()),
        }
    }

    /// Whether the same request could work later.
    pub fn is_transient(&self) -> bool {
        match self {
            Failure::Throttled { .. } | Failure::Network(_) => true,
            Failure::Status(s) => *s >= 500 || *s == 408,
            Failure::Changed | Failure::Elsewhere(_) | Failure::Fatal(_) => false,
        }
    }

    pub fn into_error(self) -> Error {
        match self {
            Failure::Throttled { status, .. } | Failure::Status(status) => Error::Status { status },
            Failure::Network(reason) => Error::Network(reason),
            Failure::Changed | Failure::Elsewhere(_) => Error::Changed,
            Failure::Fatal(e) => e,
        }
    }
}

impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        match e {
            Error::Network(reason) => Failure::Network(reason),
            e => Failure::Fatal(e),
        }
    }
}

impl From<reqwest::Error> for Failure {
    fn from(e: reqwest::Error) -> Self {
        Error::from(e).into()
    }
}

/// Parses `Retry-After`, in seconds or as a date.
fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let value = headers.get(header::RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(seconds) = value.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let date = httpdate::parse_http_date(value).ok()?;
    date.duration_since(SystemTime::now()).ok()
}

/// Counts consecutive failures and spaces out the attempts.
pub(crate) struct Backoff {
    pub failures: u32,
    retries: u32,
    base: Duration,
}

impl Backoff {
    pub fn new(options: &Options) -> Self {
        Self {
            failures: 0,
            retries: options.retries,
            base: options.retry_delay,
        }
    }

    /// Returns how long to wait, or `None` when it is time to give up.
    pub fn next(&mut self, failure: &Failure) -> Option<Duration> {
        self.failures += 1;
        if self.failures > self.retries {
            return None;
        }
        let doubled = self.base * 2u32.saturating_pow(self.failures - 1).min(1 << 10);
        let asked = match failure {
            Failure::Throttled { after, .. } => after.unwrap_or_default(),
            _ => Duration::ZERO,
        };
        Some(doubled.max(asked).min(MAX_DELAY))
    }
}
