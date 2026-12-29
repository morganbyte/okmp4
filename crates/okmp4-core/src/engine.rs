//! Downloads one file: in parallel when the server supports ranges.

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use reqwest::header::{self, HeaderValue};
use reqwest::{Client, StatusCode, Url};
use tokio::task::{JoinHandle, JoinSet, spawn_blocking};
use tokio::time::{Instant, MissedTickBehavior, interval};
use tokio_util::sync::CancellationToken;

use crate::failure::{Backoff, Failure};
use crate::job::Job;
use crate::pacer::{Pacer, Verdict};
use crate::plan::{MIN_SPLIT, Missing, Plan};
use crate::probe::{Remote, content_length, content_range};
use crate::state::{Files, Match, State};
use crate::{Error, Event, Notice};

/// Data held in memory per connection before writing.
const BUFFER: usize = 256 * 1024;
/// Slow connections write at least this often, so little is lost if we die.
const FLUSH_EVERY: Duration = Duration::from_secs(1);
pub(crate) const TICK: Duration = Duration::from_millis(125);
pub(crate) const SAVE_EVERY: Duration = Duration::from_secs(5);

impl<F: Fn(Event)> Job<'_, F> {
    /// Transfer in one go, for servers without range support.
    pub async fn single(&self, remote: &Remote, files: &Files, part: File) -> Result<u64, Failure> {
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
                buffer = write(part, &files.part, buffer, written).await?;
                written += len;
            }
            if reported.elapsed() >= TICK {
                reported = Instant::now();
                (self.on_event)(Event::Progress {
                    downloaded: written,
                    total: remote.total,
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
        sync(part, &files.part).await?;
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
        let other = files.saved_url().is_some_and(|u| u != state.url);
        if other && !self.options.force && !self.restart {
            return Err(Error::PartialConflict(files.target.clone()));
        }
        if let Some(saved) = files.load::<State>() {
            let intact = part.metadata().map_err(Error::io(&files.part))?.len() == total;
            match saved.compare(state) {
                Match::Resume if intact => {
                    state.missing = saved.missing;
                    resume = true;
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

    pub async fn parallel(
        &self,
        remote: &Remote,
        total: u64,
        files: &Files,
        part: File,
    ) -> Result<u64, Failure> {
        let mut state = State::new(&self.link.url, remote, total);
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
            Ok(()) => sync(&shared.part, &files.part).await?,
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
        let mut pacer = Pacer::new(self.options);
        shared.plan().spread(pacer.limit());
        let mut saved = Instant::now();
        let mut tick = interval(TICK);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);

        loop {
            if !pacer.is_holding() {
                while workers.len() < pacer.limit() {
                    let Some((id, range)) = shared.plan().take() else {
                        break;
                    };
                    workers.spawn(shared.clone().work(id, range));
                }
            }
            shared.surplus.store(
                workers.len().saturating_sub(pacer.limit()),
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
                        pacer.progressed();
                    }
                    let Err(failure) = result else { continue };
                    let received = shared.received.load(Ordering::Relaxed);
                    match pacer.failed(&failure, progressed, workers.len(), received) {
                        Verdict::Retry(delay) => self.notify_retry(delay, failure),
                        Verdict::Wait => {}
                        Verdict::GiveUp => return Err(failure),
                    }
                }
                _ = tick.tick() => {
                    let downloaded = shared.plan().downloaded();
                    (self.on_event)(Event::Progress {
                        downloaded,
                        total: Some(shared.total),
                        connections: workers.len(),
                    });

                    pacer.tick(shared.received.load(Ordering::Relaxed), workers.len());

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
            buffer = write(&self.part, &self.files.part, buffer, claim.offset).await?;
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
pub(crate) async fn write(
    part: &Arc<File>,
    path: &Path,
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
    .map_err(Error::io(path))
}

pub(crate) async fn sync(part: &Arc<File>, path: &Path) -> Result<(), Error> {
    let part = part.clone();
    spawn_blocking(move || part.sync_data())
        .await
        .expect("syncing does not panic")
        .map_err(Error::io(path))
}

/// Persists progress. The data is synced before the state that vouches for it,
/// so a power cut can lose progress but never corrupt the result.
fn save(shared: &Arc<Shared>, mut state: State) -> impl Future<Output = Result<(), Error>> + use<> {
    let shared = shared.clone();
    async move {
        state.missing = shared.plan().missing();
        sync(&shared.part, &shared.files.part).await?;
        spawn_blocking(move || shared.files.save(&state))
            .await
            .expect("saving does not panic")
    }
}

const _: () = assert!(
    MIN_SPLIT as usize >= BUFFER,
    "a split must outlast one write"
);
