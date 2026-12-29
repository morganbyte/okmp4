//! Entry points: what the caller asks for and how each kind of link is handled.

use std::path::PathBuf;
use std::time::Duration;

use reqwest::header::{self, HeaderMap, HeaderValue};
use reqwest::{Client, Url};
use tokio_util::sync::CancellationToken;

use crate::failure::{Backoff, Failure};
use crate::format::{Format, Preferences, select};
use crate::link::VideoLink;
use crate::name::{stream_name, title_stem};
use crate::probe::{Link, Remote, probe};
use crate::search::name_for;
use crate::state::{Files, is_mirror, public_url};
use crate::{Error, Event, Listing, Notice, StreamFormat};

/// How to download.
#[derive(Debug, Clone)]
pub struct Options {
    /// Destination file, or directory if it exists or ends in `/`. Defaults to
    /// the current directory with the name given by the server.
    pub output: Option<PathBuf>,
    /// Upper bound for parallel connections. The engine may use fewer.
    pub connections: usize,
    /// Replace an existing file, or an unfinished download from another link.
    pub force: bool,
    /// Consecutive failures without progress before giving up.
    pub retries: u32,
    /// Delay before the first retry. It doubles each time.
    pub retry_delay: Duration,
    /// Give up on a connection that sends nothing for this long.
    pub timeout: Duration,
    /// Which version of a stream to choose.
    pub preferences: Preferences,
    /// Download the programs that a stream needs when they are missing.
    pub auto_install: bool,
    /// Where to keep those programs. Defaults to the data directory of the user.
    pub programs_dir: Option<PathBuf>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            output: None,
            connections: 16,
            force: false,
            retries: 8,
            retry_delay: Duration::from_millis(500),
            timeout: Duration::from_secs(30),
            preferences: Preferences::default(),
            auto_install: true,
            programs_dir: None,
        }
    }
}

/// A finished download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// Where the file is.
    pub path: PathBuf,
    /// Its size in bytes.
    pub size: u64,
}

/// Downloads the video at `link`: a file, an HLS or DASH stream, or a web page
/// that shows one of them. If a page has several videos, takes the first one.
///
/// Dropping the future leaves the last saved state behind, up to a few seconds
/// old. Cancelling through `cancel` saves the exact progress first.
///
/// # Errors
///
/// See [`Error`]. After [`Error::Network`] or [`Error::Cancelled`], calling
/// again with the same arguments resumes the download if the server allows it.
pub async fn download(
    link: &VideoLink,
    options: &Options,
    cancel: &CancellationToken,
    on_event: impl Fn(Event),
) -> Result<Outcome, Error> {
    let job = Job::new(link, options, cancel, &on_event)?;
    job.run().await.map_err(Failure::into_error)
}

/// Tells what a link offers, without downloading it.
///
/// # Errors
///
/// See [`Error`].
pub async fn list(
    link: &VideoLink,
    options: &Options,
    cancel: &CancellationToken,
    on_event: impl Fn(Event),
) -> Result<Listing, Error> {
    let job = Job::new(link, options, cancel, &on_event)?;
    job.list().await.map_err(Failure::into_error)
}

fn client(options: &Options, link: &VideoLink) -> Result<Client, Error> {
    let mut headers = HeaderMap::new();
    headers.insert(header::ACCEPT, HeaderValue::from_static("*/*"));
    // Byte ranges and sizes only make sense on the untransformed file.
    headers.insert(
        header::ACCEPT_ENCODING,
        HeaderValue::from_static("identity"),
    );
    // Many servers only deliver a video to visitors of their own site.
    if let Some(referer) = &link.referer
        && let Ok(value) = referer.as_str().parse()
    {
        headers.insert(header::REFERER, value);
    }
    Ok(Client::builder()
        .cookie_provider(link.cookies.clone())
        .user_agent(concat!("okmp4/", env!("CARGO_PKG_VERSION")))
        .default_headers(headers)
        // HTTP/2 would put every segment on one TCP connection, which defeats
        // the purpose of opening several. See docs/adr/0003.
        .http1_only()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(options.timeout)
        .build()?)
}

/// With two servers, this misses the right one once in a thousand times.
const MAX_VISITS: usize = 10;

pub(crate) struct Job<'a, F> {
    pub client: Client,
    pub link: VideoLink,
    pub options: &'a Options,
    pub cancel: &'a CancellationToken,
    pub on_event: &'a F,
    /// Discard an unfinished download of this video from another server.
    pub restart: bool,
}

impl<'a, F: Fn(Event)> Job<'a, F> {
    fn new(
        link: &VideoLink,
        options: &'a Options,
        cancel: &'a CancellationToken,
        on_event: &'a F,
    ) -> Result<Self, Error> {
        Ok(Self {
            client: client(options, link)?,
            link: link.clone(),
            options,
            cancel,
            on_event,
            restart: false,
        })
    }

    /// The same job for something found on the way.
    pub fn for_link(&self, link: &VideoLink) -> Result<Self, Error> {
        Self::new(link, self.options, self.cancel, self.on_event)
    }

    async fn run(&self) -> Result<Outcome, Failure> {
        let first = self.find().await?;
        let Link::Page { url } = first else {
            return self.media(first).await;
        };
        let videos = self.search(&url).await?;
        let chosen = videos.iter().find(|v| v.selected);
        let job = self.for_link(&chosen.expect("one is always selected").link)?;
        job.media(job.find().await?).await
    }

    async fn media(&self, first: Link) -> Result<Outcome, Failure> {
        match self.attempt(first).await {
            Err(Failure::Elsewhere(saved)) => {
                let job = self.go_back_to(&saved).await?;
                job.attempt(job.find().await?).await
            }
            result => result,
        }
    }

    /// Asks the page for links until one points to the server where the
    /// unfinished download began. Others may cut the video in different pieces,
    /// so the only alternative is to start over.
    async fn go_back_to(&self, saved: &str) -> Result<Self, Failure> {
        for _ in 0..MAX_VISITS {
            let Some(url) = self.new_link(saved).await? else {
                continue;
            };
            return Ok(self.for_link(&VideoLink {
                url,
                ..self.link.clone()
            })?);
        }
        Ok(Self {
            restart: true,
            ..self.for_link(&self.link)?
        })
    }

    /// Fails if there is progress that this link cannot continue, but another
    /// one from the same page could.
    pub fn check_server(&self, files: &Files) -> Result<(), Failure> {
        let own = public_url(&self.link.url);
        match files.saved_url() {
            Some(saved)
                if self.link.page.is_some()
                    && !self.restart
                    && !self.options.force
                    && is_mirror(&saved, &own) =>
            {
                Err(Failure::Elsewhere(saved))
            }
            _ => Ok(()),
        }
    }

    async fn attempt(&self, first: Link) -> Result<Outcome, Failure> {
        let mut first = Some(first);
        // A changed file restarts the download. If range requests keep failing
        // the check, the last attempt does without them.
        for ranges in [true, true, false] {
            let found = match first.take() {
                Some(link) => link,
                None => self.find().await?,
            };
            let result = match found {
                Link::File(remote) => self.file(remote, ranges).await,
                Link::Stream { url, protocol } => {
                    let title = self.link.name.as_deref().map(title_stem);
                    let title = title.filter(|t| !t.is_empty());
                    let name = title.unwrap_or_else(|| stream_name(&self.link.url));
                    self.stream(&url, protocol, &name).await
                }
                Link::Page { .. } => {
                    Err(Error::Unsupported("the link stopped pointing to a video").into())
                }
            };
            match result {
                Err(Failure::Changed) => (self.on_event)(Event::Notice(Notice::Restarted)),
                result => return result,
            }
        }
        Err(Failure::Changed)
    }

    async fn list(&self) -> Result<Listing, Failure> {
        let (url, protocol) = match self.find().await? {
            Link::Stream { url, protocol } => (url, protocol),
            Link::Page { url } => return Ok(Listing::Page(self.search(&url).await?)),
            Link::File(remote) => {
                return Ok(Listing::File {
                    name: name_for(&self.link, &remote.name),
                    size: remote.total,
                });
            }
        };
        let formats = self.formats(&url, protocol).await?;
        // Nothing gets selected when everything is protected.
        let selected = select(&formats, self.options.preferences).unwrap_or_default();
        let describe = |(i, f): (usize, Format)| StreamFormat {
            kind: f.kind,
            width: f.width,
            height: f.height,
            fps: f.fps,
            bitrate: f.bitrate,
            codecs: f.codecs,
            language: f.language,
            protected: f.protected,
            selected: selected.contains(&i),
        };
        let formats = formats.into_iter().enumerate().map(describe);
        Ok(Listing::Stream(formats.collect()))
    }

    async fn find(&self) -> Result<Link, Failure> {
        self.retry(async || probe(&self.client, &self.link.url).await)
            .await
    }

    async fn file(&self, mut remote: Remote, ranges: bool) -> Result<Outcome, Failure> {
        remote.ranges &= ranges;
        let files = Files::new(self.target(&name_for(&self.link, &remote.name))?);
        files.check_target(self.options.force)?;
        self.check_server(&files)?;
        let part = files.open_part()?;
        let size = match remote.total {
            Some(total) if remote.ranges => self.parallel(&remote, total, &files, part).await?,
            _ => self.single(&remote, &files, part).await?,
        };
        files.finish(self.options.force)?;
        Ok(Outcome {
            path: files.target,
            size,
        })
    }

    /// Repeats an operation until it works or there is no point in insisting.
    pub async fn retry<T>(
        &self,
        operation: impl AsyncFn() -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        let mut backoff = Backoff::new(self.options);
        loop {
            let result = tokio::select! {
                () = self.cancel.cancelled() => return Err(Error::Cancelled.into()),
                result = operation() => result,
            };
            match result {
                Err(failure) if failure.is_transient() => self.wait(&mut backoff, failure).await?,
                result => return result,
            }
        }
    }

    /// Reads a whole resource into memory. Also returns its final address.
    pub async fn fetch(
        &self,
        url: &Url,
        limit: u64,
        report: bool,
    ) -> Result<(Vec<u8>, Url), Failure> {
        self.retry(async || {
            let mut response = self.client.get(url.clone()).send().await?;
            if !response.status().is_success() {
                return Err(Failure::from_status(response.status(), response.headers()));
            }
            let mut data = Vec::new();
            while let Some(chunk) = response.chunk().await? {
                data.extend_from_slice(&chunk);
                if data.len() as u64 > limit {
                    return Err(Error::Unsupported("the server sent too much data").into());
                }
                if report {
                    (self.on_event)(Event::Progress {
                        downloaded: data.len() as u64,
                        total: Some(limit),
                        connections: 1,
                    });
                }
            }
            Ok((data, response.url().clone()))
        })
        .await
    }

    /// Sleeps before a retry, or returns the failure if there are none left.
    pub async fn wait(&self, backoff: &mut Backoff, failure: Failure) -> Result<(), Failure> {
        let Some(delay) = backoff.next(&failure) else {
            return Err(failure);
        };
        self.notify_retry(delay, failure);
        tokio::select! {
            () = self.cancel.cancelled() => Err(Error::Cancelled.into()),
            () = tokio::time::sleep(delay) => Ok(()),
        }
    }

    pub fn notify_retry(&self, delay: Duration, failure: Failure) {
        (self.on_event)(Event::Notice(Notice::Retrying {
            delay,
            reason: failure.into_error().to_string(),
        }));
    }

    pub fn target(&self, name: &str) -> Result<PathBuf, Error> {
        let Some(output) = &self.options.output else {
            return Ok(PathBuf::from(name));
        };
        let is_dir = output.is_dir() || output.as_os_str().as_encoded_bytes().ends_with(b"/");
        let target = if is_dir {
            output.join(name)
        } else {
            output.clone()
        };
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(Error::io(parent))?;
        }
        Ok(target)
    }
}
