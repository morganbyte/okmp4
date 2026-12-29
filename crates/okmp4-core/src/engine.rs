//! Runs a download from start to finish.

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use reqwest::header::{self, HeaderMap, HeaderValue};
use reqwest::{Client, StatusCode, Url};
use tokio::task::{JoinHandle, JoinSet, spawn_blocking};
use tokio::time::{Instant, MissedTickBehavior, interval};
use tokio_util::sync::CancellationToken;

use crate::plan::{MIN_SPLIT, Missing, Plan};
use crate::probe::{Remote, content_length, content_range, probe};
use crate::state::{Files, Match, State};
use crate::tuner::Tuner;
use crate::{Error, Event, Notice};

/// Data held in memory per connection before writing.
const BUFFER: usize = 256 * 1024;
/// Slow connections write at least this often, so little is lost if we die.
const FLUSH_EVERY: Duration = Duration::from_secs(1);
const TICK: Duration = Duration::from_millis(125);
const SAVE_EVERY: Duration = Duration::from_secs(5);
/// Time for new connections to reach full speed before measuring them.
const WARM_UP: Duration = Duration::from_millis(250);
const MEASURE: Duration = Duration::from_millis(500);
const MAX_DELAY: Duration = Duration::from_secs(60);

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

/// Downloads the video file at `url`.
///
/// Dropping the future leaves the last saved state behind, up to a few seconds
/// old. Cancelling through `cancel` saves the exact progress first.
///
/// # Errors
///
/// See [`Error`]. After [`Error::Network`] or [`Error::Cancelled`], calling
/// again with the same arguments resumes the download if the server allows it.
pub async fn download(
    url: &str,
    options: &Options,
    cancel: &CancellationToken,
    on_event: impl Fn(Event),
) -> Result<Outcome, Error> {
    let source = Url::parse(url.trim()).map_err(|e| Error::InvalidUrl(e.to_string()))?;
    if !matches!(source.scheme(), "http" | "https") {
        return Err(Error::InvalidUrl(format!(
            "unsupported scheme \"{}\"",
            source.scheme()
        )));
    }
    let job = Job {
        client: client(options)?,
        source,
        options,
        cancel,
        on_event: &on_event,
    };
    // A changed file restarts the download. If range requests keep failing the
    // check, the last attempt does without them.
    for ranges in [true, true, false] {
        match job.attempt(ranges).await {
            Err(Failure::Changed) => on_event(Event::Notice(Notice::Restarted)),
            Err(Failure::Fatal(e)) => return Err(e),
            Err(f) => return Err(f.into_error()),
            Ok(outcome) => return Ok(outcome),
        }
    }
    Err(Error::Changed)
}

fn client(options: &Options) -> Result<Client, Error> {
    let mut headers = HeaderMap::new();
    headers.insert(header::ACCEPT, HeaderValue::from_static("*/*"));
    // Byte ranges and sizes only make sense on the untransformed file.
    headers.insert(
        header::ACCEPT_ENCODING,
        HeaderValue::from_static("identity"),
    );
    Ok(Client::builder()
        .user_agent(concat!("okmp4/", env!("CARGO_PKG_VERSION")))
        .default_headers(headers)
        // HTTP/2 would put every segment on one TCP connection, which defeats
        // the purpose of opening several. See docs/adr/0003.
        .http1_only()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(options.timeout)
        .build()?)
}

/// Why a transfer stopped, and therefore what to do next.
#[derive(Debug)]
enum Failure {
    /// The server asked us to slow down.
    Throttled {
        status: u16,
        after: Option<Duration>,
    },
    Status(u16),
    Network(String),
    Changed,
    Fatal(Error),
}

impl Failure {
    fn from_status(status: StatusCode, headers: &HeaderMap) -> Self {
        match status {
            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => Failure::Throttled {
                status: status.as_u16(),
                after: retry_after(headers),
            },
            _ => Failure::Status(status.as_u16()),
        }
    }

    /// Whether the same request could work later.
    fn is_transient(&self) -> bool {
        match self {
            Failure::Throttled { .. } | Failure::Network(_) => true,
            Failure::Status(s) => *s >= 500 || *s == 408,
            Failure::Changed | Failure::Fatal(_) => false,
        }
    }

    fn into_error(self) -> Error {
        match self {
            Failure::Throttled { status, .. } | Failure::Status(status) => Error::Status { status },
            Failure::Network(reason) => Error::Network(reason),
            Failure::Changed => Error::Changed,
            Failure::Fatal(e) => e,
        }
    }
}

impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        Failure::Fatal(e)
    }
}

impl From<reqwest::Error> for Failure {
    fn from(e: reqwest::Error) -> Self {
        Failure::Network(Error::from(e).to_string().replace("network error: ", ""))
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
struct Backoff {
    failures: u32,
    retries: u32,
    base: Duration,
}

impl Backoff {
    fn new(options: &Options) -> Self {
        Self {
            failures: 0,
            retries: options.retries,
            base: options.retry_delay,
        }
    }

    /// Returns how long to wait, or `None` when it is time to give up.
    fn next(&mut self, failure: &Failure) -> Option<Duration> {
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

struct Job<'a, F> {
    client: Client,
    source: Url,
    options: &'a Options,
    cancel: &'a CancellationToken,
    on_event: &'a F,
}

impl<F: Fn(Event)> Job<'_, F> {
    async fn attempt(&self, ranges: bool) -> Result<Outcome, Failure> {
        let mut remote = self.probe().await?;
        remote.ranges &= ranges;

        let files = Files::new(self.target(&remote.name)?);
        files.check_target(self.options.force)?;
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

    async fn probe(&self) -> Result<Remote, Failure> {
        let mut backoff = Backoff::new(self.options);
        loop {
            let failure = tokio::select! {
                () = self.cancel.cancelled() => return Err(Error::Cancelled.into()),
                r = probe(&self.client, &self.source) => match r {
                    Ok(remote) => return Ok(remote),
                    Err(Error::Network(reason)) => Failure::Network(reason),
                    Err(Error::Status { status }) => Failure::Status(status),
                    Err(e) => return Err(e.into()),
                }
            };
            let throttled = matches!(failure, Failure::Status(429));
            if !throttled && !failure.is_transient() {
                return Err(failure);
            }
            self.wait(&mut backoff, failure).await?;
        }
    }

    /// Sleeps before a retry, or returns the failure if there are none left.
    async fn wait(&self, backoff: &mut Backoff, failure: Failure) -> Result<(), Failure> {
        let Some(delay) = backoff.next(&failure) else {
            return Err(failure);
        };
        self.notify_retry(delay, failure);
        tokio::select! {
            () = self.cancel.cancelled() => Err(Error::Cancelled.into()),
            () = tokio::time::sleep(delay) => Ok(()),
        }
    }

    fn notify_retry(&self, delay: Duration, failure: Failure) {
        (self.on_event)(Event::Notice(Notice::Retrying {
            delay,
            reason: failure.into_error().to_string(),
        }));
    }

    fn target(&self, name: &str) -> Result<PathBuf, Error> {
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

    /// Transfer in one go, for servers without range support.
    async fn single(&self, remote: &Remote, files: &Files, part: File) -> Result<u64, Failure> {
        files.discard_state()?;
        let part = Arc::new(part);
        let mut backoff = Backoff::new(self.options);
        loop {
            (self.on_event)(Event::Started {
                path: files.target.clone(),
                total: remote.total,
                resumed: 0,
                ranges: false,
            });
            let result = tokio::select! {
                () = self.cancel.cancelled() => Err(Error::Cancelled.into()),
                r = self.single_try(remote, files, &part) => r,
            };
            match result {
                Err(failure) if failure.is_transient() => {
                    if let Err(e) = self.wait(&mut backoff, failure).await {
                        files.discard_part()?;
                        return Err(e);
                    }
                }
                Err(failure) => {
                    // Without ranges the partial data can never be reused.
                    files.discard_part()?;
                    return Err(failure);
                }
                ok => return ok,
            }
        }
    }

    async fn single_try(
        &self,
        remote: &Remote,
        files: &Files,
        part: &Arc<File>,
    ) -> Result<u64, Failure> {
        part.set_len(0).map_err(Error::io(&files.part))?;
        let mut response = self.client.get(remote.url.clone()).send().await?;
        if response.status() != StatusCode::OK {
            return Err(Failure::from_status(response.status(), response.headers()));
        }
        let expected = content_length(response.headers());
        let mut written = 0;
        let mut buffer = Vec::with_capacity(BUFFER);
        let mut reported = Instant::now();
        loop {
            let chunk = response.chunk().await?;
            if let Some(chunk) = &chunk {
                buffer.extend_from_slice(chunk);
            }
            if buffer.len() >= BUFFER || chunk.is_none() {
                let len = buffer.len() as u64;
                buffer = write(part, files, buffer, written).await?;
                written += len;
            }
            if reported.elapsed() >= TICK {
                reported = Instant::now();
                (self.on_event)(Event::Progress {
                    downloaded: written,
                    connections: 1,
                });
            }
            if chunk.is_none() {
                break;
            }
        }
        if expected.is_some_and(|e| e != written) {
            return Err(Failure::Network("the connection closed early".into()));
        }
        sync(part, files).await?;
        Ok(written)
    }

    /// Prepares the partial file and returns what is missing.
    fn prepare(
        &self,
        state: &mut State,
        total: u64,
        files: &Files,
        part: &File,
    ) -> Result<(), Error> {
        let mut resume = false;
        if let Some(saved) = files.load() {
            let intact = part.metadata().map_err(Error::io(&files.part))?.len() == total;
            match saved.compare(state) {
                Match::Resume if intact => {
                    state.missing = saved.missing;
                    resume = true;
                }
                Match::OtherLink if !self.options.force => {
                    return Err(Error::PartialConflict(files.target.clone()));
                }
                Match::Resume | Match::Stale => {
                    (self.on_event)(Event::Notice(Notice::Restarted));
                }
                Match::OtherLink => {}
            }
        }
        if !resume {
            // The state goes first: old state must never describe new data.
            files.discard_state()?;
            part.set_len(0).map_err(Error::io(&files.part))?;
            part.set_len(total).map_err(Error::io(&files.part))?;
            files.save(state)?;
        }
        Ok(())
    }

    async fn parallel(
        &self,
        remote: &Remote,
        total: u64,
        files: &Files,
        part: File,
    ) -> Result<u64, Failure> {
        let mut state = State::new(&self.source, remote, total);
        self.prepare(&mut state, total, files, &part)?;
        let plan = Plan::resume(total, &state.missing);
        (self.on_event)(Event::Started {
            path: files.target.clone(),
            total: Some(total),
            resumed: plan.downloaded(),
            ranges: true,
        });
        let shared = Arc::new(Shared {
            client: self.client.clone(),
            url: remote.url.clone(),
            validator: remote.validator().and_then(|v| v.parse().ok()),
            total,
            part: Arc::new(part),
            files: files.clone(),
            plan: Mutex::new(plan),
            received: AtomicU64::new(0),
            surplus: AtomicUsize::new(0),
            stop: CancellationToken::new(),
        });

        let result = self.coordinate(&shared, &state).await;
        match result {
            Ok(()) => sync(&shared.part, files).await?,
            // The next attempt starts over with a new state.
            Err(Failure::Changed) => files.discard_state()?,
            Err(_) => save(&shared, state.clone()).await?,
        }
        result.map(|()| total)
    }

    /// Keeps the right number of workers running until nothing is missing.
    /// All workers have stopped when this returns.
    async fn coordinate(&self, shared: &Arc<Shared>, state: &State) -> Result<(), Failure> {
        let mut workers = JoinSet::new();
        let mut saving: Option<JoinHandle<Result<(), Error>>> = None;
        let result = self
            .supervise(shared, state, &mut workers, &mut saving)
            .await;
        shared.stop.cancel();
        while workers.join_next().await.is_some() {}
        if let Some(task) = saving {
            // The caller saves again, so this result does not matter.
            let _ = task.await;
        }
        result
    }

    async fn supervise(
        &self,
        shared: &Arc<Shared>,
        state: &State,
        workers: &mut JoinSet<(usize, bool, Result<(), Failure>)>,
        saving: &mut Option<JoinHandle<Result<(), Error>>>,
    ) -> Result<(), Failure> {
        let mut tuner = Tuner::new(self.options.connections);
        shared.plan().spread(tuner.limit());
        let mut backoff = Backoff::new(self.options);
        let mut hold_until = Instant::now();
        let mut meter = Meter::new();
        let mut received_at_failure = 0;
        let mut saved = Instant::now();
        let mut tick = interval(TICK);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);

        loop {
            if Instant::now() >= hold_until {
                while workers.len() < tuner.limit() {
                    let Some((id, range)) = shared.plan().take() else {
                        break;
                    };
                    workers.spawn(shared.clone().work(id, range));
                }
            }
            shared.surplus.store(
                workers.len().saturating_sub(tuner.limit()),
                Ordering::Relaxed,
            );
            if workers.is_empty() && shared.plan().is_complete() {
                return Ok(());
            }

            tokio::select! {
                () = self.cancel.cancelled() => return Err(Error::Cancelled.into()),
                Some(joined) = workers.join_next() => {
                    let (id, progressed, result) = joined.expect("workers do not panic");
                    shared.plan().release(id);
                    if progressed {
                        backoff.failures = 0;
                    }
                    let Err(failure) = result else { continue };
                    let others = workers.len();
                    let holding = Instant::now() < hold_until;
                    let received = shared.received.load(Ordering::Relaxed);
                    // Tells a connection limit from a general outage.
                    let flowing = received > received_at_failure;
                    received_at_failure = received;
                    match &failure {
                        Failure::Throttled { .. } if !holding => tuner.throttled(others + 1),
                        Failure::Throttled { .. } => tuner.refused(others),
                        f if f.is_transient() => {
                            if !progressed && flowing && others > 0 {
                                tuner.refused(others);
                            }
                        }
                        // Rejected while others are accepted, such as a 403 for
                        // opening too many connections.
                        Failure::Status(_) if others > 0 => tuner.refused(others),
                        _ => return Err(failure),
                    }
                    meter.reset();
                    // Connections that die together count as one failure.
                    if holding {
                        continue;
                    }
                    let Some(delay) = backoff.next(&failure) else {
                        return Err(failure);
                    };
                    hold_until = Instant::now() + delay;
                    self.notify_retry(delay, failure);
                }
                _ = tick.tick() => {
                    let downloaded = shared.plan().downloaded();
                    (self.on_event)(Event::Progress { downloaded, connections: workers.len() });

                    let received = shared.received.load(Ordering::Relaxed);
                    let full = workers.len() == tuner.limit();
                    if let Some(speed) = meter.measure(received, full) {
                        let before = tuner.limit();
                        tuner.sample(speed);
                        if tuner.limit() != before {
                            meter.reset();
                        }
                    }

                    if let Some(task) = saving.take_if(|t| t.is_finished()) {
                        task.await.expect("saving does not panic")?;
                    }
                    if saving.is_none() && saved.elapsed() >= SAVE_EVERY {
                        saved = Instant::now();
                        *saving = Some(tokio::spawn(save(shared, state.clone())));
                    }
                }
            }
        }
    }
}

/// Measures speed over a window during which conditions did not change.
struct Meter {
    since: Instant,
    start: Option<(Instant, u64)>,
}

impl Meter {
    fn new() -> Self {
        Self {
            since: Instant::now(),
            start: None,
        }
    }

    fn reset(&mut self) {
        *self = Self::new();
    }

    /// `full` tells whether every allowed connection is in use.
    fn measure(&mut self, received: u64, full: bool) -> Option<f64> {
        if !full {
            self.reset();
            return None;
        }
        match self.start {
            None => {
                if self.since.elapsed() >= WARM_UP {
                    self.start = Some((Instant::now(), received));
                }
                None
            }
            Some((at, _)) if at.elapsed() < MEASURE => None,
            Some((at, before)) => {
                let speed = (received - before) as f64 / at.elapsed().as_secs_f64();
                self.start = Some((Instant::now(), received));
                Some(speed)
            }
        }
    }
}

/// What the workers of one download have in common.
struct Shared {
    client: Client,
    url: Url,
    validator: Option<HeaderValue>,
    total: u64,
    part: Arc<File>,
    files: Files,
    plan: Mutex<Plan>,
    /// Bytes that arrived, written or not. Smoother than the plan for speed.
    received: AtomicU64,
    /// How many workers should stop at the next opportunity.
    surplus: AtomicUsize,
    stop: CancellationToken,
}

impl Shared {
    fn plan(&self) -> MutexGuard<'_, Plan> {
        self.plan.lock().expect("no panics while holding the plan")
    }

    /// Downloads one segment. Returns its id, whether any byte was written, and
    /// the result. `Ok` does not imply that the segment is complete.
    async fn work(
        self: Arc<Self>,
        id: usize,
        range: Missing,
    ) -> (usize, bool, Result<(), Failure>) {
        let mut progressed = false;
        let result = tokio::select! {
            () = self.stop.cancelled() => return (id, progressed, Ok(())),
            r = self.request(range) => r,
        };
        let result = match result {
            Ok(response) => self.receive(id, response, &mut progressed).await,
            Err(e) => Err(e),
        };
        (id, progressed, result)
    }

    async fn request(&self, range: Missing) -> Result<reqwest::Response, Failure> {
        let mut request = self.client.get(self.url.clone()).header(
            header::RANGE,
            format!("bytes={}-{}", range.start, range.end - 1),
        );
        if let Some(validator) = &self.validator {
            request = request.header(header::IF_RANGE, validator);
        }
        let response = request.send().await?;
        match response.status() {
            StatusCode::PARTIAL_CONTENT => {}
            // A full response means that the validator no longer matches.
            StatusCode::OK | StatusCode::RANGE_NOT_SATISFIABLE => return Err(Failure::Changed),
            status => return Err(Failure::from_status(status, response.headers())),
        }
        match content_range(response.headers()) {
            Some(r) if r.start == range.start && r.total.is_none_or(|t| t == self.total) => {
                Ok(response)
            }
            _ => Err(Failure::Changed),
        }
    }

    async fn receive(
        &self,
        id: usize,
        mut response: reqwest::Response,
        progressed: &mut bool,
    ) -> Result<(), Failure> {
        let mut buffer = Vec::with_capacity(BUFFER + 64 * 1024);
        let mut flushed = Instant::now();
        loop {
            let next = tokio::select! {
                () = self.stop.cancelled() => Ok(None),
                chunk = response.chunk() => chunk,
            };
            let stopped = !matches!(next, Ok(Some(_)));
            if let Ok(Some(chunk)) = &next {
                self.received
                    .fetch_add(chunk.len() as u64, Ordering::Relaxed);
                buffer.extend_from_slice(chunk);
                if buffer.len() < BUFFER && flushed.elapsed() < FLUSH_EVERY {
                    continue;
                }
            }

            // Whatever arrived before an error is still good.
            let claim = self.plan().claim(id, buffer.len());
            buffer.truncate(claim.len);
            *progressed |= claim.len > 0;
            buffer = write(&self.part, &self.files, buffer, claim.offset).await?;
            flushed = Instant::now();
            if self.plan().commit(id) {
                return Ok(());
            }
            next?;
            if self.stop.is_cancelled() || self.should_retire() {
                return Ok(());
            }
            if stopped {
                return Err(Failure::Network("the connection closed early".into()));
            }
        }
    }

    fn should_retire(&self) -> bool {
        self.surplus
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
            .is_ok()
    }
}

/// Writes the buffer at `offset` and returns it empty, to be reused.
async fn write(
    part: &Arc<File>,
    files: &Files,
    mut buffer: Vec<u8>,
    offset: u64,
) -> Result<Vec<u8>, Error> {
    let part = part.clone();
    spawn_blocking(move || {
        part.write_all_at(&buffer, offset)?;
        buffer.clear();
        Ok(buffer)
    })
    .await
    .expect("writing does not panic")
    .map_err(Error::io(&files.part))
}

async fn sync(part: &Arc<File>, files: &Files) -> Result<(), Error> {
    let part = part.clone();
    spawn_blocking(move || part.sync_data())
        .await
        .expect("syncing does not panic")
        .map_err(Error::io(&files.part))
}

/// Persists progress. The data is synced before the state that vouches for it,
/// so a power cut can lose progress but never corrupt the result.
fn save(shared: &Arc<Shared>, mut state: State) -> impl Future<Output = Result<(), Error>> + use<> {
    let shared = shared.clone();
    async move {
        state.missing = shared.plan().missing();
        sync(&shared.part, &shared.files).await?;
        spawn_blocking(move || shared.files.save(&state))
            .await
            .expect("saving does not panic")
    }
}

const _: () = assert!(
    MIN_SPLIT as usize >= BUFFER,
    "a split must outlast one write"
);
