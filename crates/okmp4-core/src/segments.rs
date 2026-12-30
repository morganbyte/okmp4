//! Downloads the segments of a stream, several at a time.
//!
//! Segments are appended to one file per track, strictly in order. Those that
//! arrive early wait in memory. This keeps resuming simple: the saved state is
//! a count of segments and the size of each file.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{File, OpenOptions};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use aes::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
use reqwest::header;
use reqwest::{Client, StatusCode, Url};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::task::{JoinHandle, JoinSet, spawn_blocking};
use tokio::time::{Instant, MissedTickBehavior, interval};

use crate::engine::{SAVE_EVERY, TICK, sync, write};
use crate::failure::Failure;
use crate::format::{Segment, SegmentKey, Track};
use crate::job::Job;
use crate::pacer::{Pacer, Verdict};
use crate::probe::content_range;
use crate::state::{Files, public_url};
use crate::stream::Chosen;
use crate::{Error, Event, Notice};

const VERSION: u32 = 2;
/// Size of the pieces when a track is one big file.
const PIECE: u64 = 4 * 1024 * 1024;
/// Limits for data waiting for an earlier segment.
const MAX_AHEAD: usize = 3;
const MAX_WAITING: usize = 192 * 1024 * 1024;
const MAX_SEGMENT: usize = 512 * 1024 * 1024;
/// Assumed when the stream does not say. Only affects the estimated size.
const DEFAULT_BITRATE: u64 = 4_000_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct State {
    version: u32,
    url: String,
    /// Identifies the exact list of segments.
    fingerprint: String,
    done: usize,
    sizes: Vec<u64>,
}

struct Item {
    track: usize,
    segment: Segment,
    /// Expected size, to estimate the total.
    weight: f64,
    /// Replaces the address in the fingerprint.
    identity: Option<String>,
}

/// Index of the item, whether any data arrived, and the segment in clear.
type Fetched = (usize, bool, Result<Vec<u8>, Failure>);

struct Output {
    path: PathBuf,
    file: Arc<File>,
}

fn items(chosen: &[Chosen]) -> Vec<Item> {
    let mut items = Vec::new();
    for (track, c) in chosen.iter().enumerate() {
        let rate = c.bitrate.unwrap_or(DEFAULT_BITRATE) as f64 / 8.0;
        items.extend(c.track.segments.iter().map(|s| Item {
            track,
            segment: s.clone(),
            identity: c.track.identity.clone(),
            weight: match s.range {
                Some((start, end)) => (end - start) as f64,
                None => s.seconds * rate,
            },
        }));
    }
    items
}

/// Queries are left out because signed links change on every visit.
fn fingerprint(items: &[Item]) -> String {
    let mut hash = Sha256::new();
    for i in items {
        let s = &i.segment;
        let source = i.identity.clone().unwrap_or_else(|| public_url(&s.url));
        let line = format!("{} {source} {:?}\n", i.track, s.range);
        hash.update(line.as_bytes());
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Expected final size: what is done plus the rest, corrected by how far off
/// the expectations have been in each track.
fn estimate(items: &[Item], state: &State) -> u64 {
    let mut total = 0.0;
    for (track, &size) in state.sizes.iter().enumerate() {
        let weight = |items: &[Item]| -> f64 {
            let own = items.iter().filter(|i| i.track == track);
            own.map(|i| i.weight).sum()
        };
        let done = weight(&items[..state.done]);
        let ratio = if done > 0.0 { size as f64 / done } else { 1.0 };
        total += size as f64 + weight(&items[state.done..]) * ratio;
    }
    total as u64
}

impl<F: Fn(Event)> Job<'_, F> {
    /// Turns a track made of one large file into pieces, if the server allows.
    pub async fn split_single_file(&self, mut track: Track) -> Result<Track, Failure> {
        let [single] = track.segments.as_slice() else {
            return Ok(track);
        };
        if single.range.is_some() || single.key.is_some() {
            return Ok(track);
        }
        let single = single.clone();
        let total = self
            .retry(async || {
                let request = self.client.get(single.url.clone());
                let response = request.header(header::RANGE, "bytes=0-0").send().await?;
                if !response.status().is_success() {
                    let (status, headers) = (response.status(), response.headers());
                    return Err(Failure::from_status(status, headers));
                }
                let partial = response.status() == StatusCode::PARTIAL_CONTENT;
                let range = content_range(response.headers()).filter(|_| partial);
                Ok(range.and_then(|r| r.total))
            })
            .await?;
        if let Some(total) = total.filter(|t| *t > PIECE) {
            let count = total.div_ceil(PIECE);
            track.segments = (0..count)
                .map(|i| Segment {
                    range: Some((i * PIECE, ((i + 1) * PIECE).min(total))),
                    seconds: single.seconds / count as f64,
                    ..single.clone()
                })
                .collect();
        }
        Ok(track)
    }

    /// Downloads every segment and returns one file per track.
    pub async fn segments(
        &self,
        chosen: &[Chosen],
        files: &Files,
    ) -> Result<Vec<PathBuf>, Failure> {
        let items = items(chosen);
        let mut state = State {
            version: VERSION,
            url: public_url(&self.link.url),
            fingerprint: fingerprint(&items),
            done: 0,
            sizes: vec![0; chosen.len()],
        };
        let outputs = self.open_tracks(&mut state, items.len(), files)?;
        (self.on_event)(Event::Started {
            path: files.target.clone(),
            total: None,
            resumed: state.sizes.iter().sum(),
            ranges: true,
        });

        let mut workers = JoinSet::new();
        let mut saving = None;
        let result = self
            .collect(
                &items,
                &mut state,
                &outputs,
                files,
                &mut workers,
                &mut saving,
            )
            .await;
        workers.shutdown().await;
        if let Some(task) = saving {
            // Saved again below, so this result does not matter.
            let _: Result<Result<(), Error>, _> = task.await;
        }
        save(&outputs, files, state).await?;
        result?;
        Ok(outputs.into_iter().map(|o| o.path).collect())
    }

    /// Opens the track files, continuing from a previous run if it matches.
    fn open_tracks(
        &self,
        state: &mut State,
        count: usize,
        files: &Files,
    ) -> Result<Vec<Output>, Error> {
        let saved_url = files.saved_url();
        if saved_url.as_ref().is_some_and(|u| *u != state.url)
            && !self.options.force
            && !self.restart
        {
            return Err(Error::PartialConflict(files.target.clone()));
        }
        let mut outputs = Vec::new();
        for i in 0..state.sizes.len() {
            let path = files.track(i);
            let file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .open(&path)
                .map_err(Error::io(&path))?;
            let file = Arc::new(file);
            outputs.push(Output { path, file });
        }

        let saved = files.load::<State>().filter(|s| {
            s.version == VERSION
                && s.url == state.url
                && s.fingerprint == state.fingerprint
                && s.done <= count
                && s.sizes.len() == outputs.len()
                && s.sizes.iter().zip(&outputs).all(|(size, o)| {
                    let actual = o.file.metadata().map_or(0, |m| m.len());
                    actual >= *size
                })
        });
        match saved {
            Some(saved) => *state = saved,
            None => {
                if saved_url.is_some() {
                    (self.on_event)(Event::Notice(Notice::Restarted));
                }
                // Old state must never describe new data.
                files.discard_state()?;
            }
        }
        for (output, size) in outputs.iter().zip(&state.sizes) {
            let file = &output.file;
            file.set_len(*size).map_err(Error::io(&output.path))?;
        }
        files.save(state)?;
        Ok(outputs)
    }

    async fn collect(
        &self,
        items: &[Item],
        state: &mut State,
        outputs: &[Output],
        files: &Files,
        workers: &mut JoinSet<Fetched>,
        saving: &mut Option<JoinHandle<Result<(), Error>>>,
    ) -> Result<(), Failure> {
        let fetcher = Arc::new(Fetcher {
            client: self.client.clone(),
            received: AtomicU64::new(0),
            keys: Mutex::default(),
        });
        let mut pacer = Pacer::new(self.options);
        let mut next = state.done;
        let mut failed = BTreeSet::new();
        let mut waiting: BTreeMap<usize, Vec<u8>> = BTreeMap::new();
        let mut waiting_bytes = 0;
        let mut saved = Instant::now();
        let mut tick = interval(TICK);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);

        while state.done < items.len() {
            while !pacer.is_holding() && workers.len() < pacer.limit() {
                let index = if let Some(index) = failed.pop_first() {
                    index
                } else {
                    let ahead = state.done + pacer.limit() * MAX_AHEAD;
                    let room = waiting_bytes < MAX_WAITING || next == state.done;
                    if next >= items.len() || next >= ahead || !room {
                        break;
                    }
                    next += 1;
                    next - 1
                };
                let segment = items[index].segment.clone();
                workers.spawn(fetcher.clone().work(index, segment));
            }

            tokio::select! {
                () = self.cancel.cancelled() => return Err(Error::Cancelled.into()),
                Some(joined) = workers.join_next() => {
                    let (index, got_data, result) = joined.expect("workers do not panic");
                    let gone = matches!(result, Err(Failure::Status(404)));
                    let data = match result {
                        Ok(data) => data,
                        Err(_) if gone && items[index].segment.optional => Vec::new(),
                        Err(failure) => {
                            failed.insert(index);
                            let received = fetcher.received.load(Ordering::Relaxed);
                            match pacer.failed(&failure, got_data, workers.len(), received) {
                                Verdict::Retry(delay) => self.notify_retry(delay, failure),
                                Verdict::Wait => {}
                                Verdict::GiveUp => return Err(failure),
                            }
                            continue;
                        }
                    };
                    pacer.progressed();
                    waiting_bytes += data.len();
                    waiting.insert(index, data);
                    while let Some(data) = waiting.remove(&state.done) {
                        waiting_bytes -= data.len();
                        let track = items[state.done].track;
                        let len = data.len() as u64;
                        let output = &outputs[track];
                        write(&output.file, &output.path, data, state.sizes[track]).await?;
                        state.sizes[track] += len;
                        state.done += 1;
                    }
                }
                _ = tick.tick() => {
                    let written: u64 = state.sizes.iter().sum();
                    let downloaded = written + waiting_bytes as u64;
                    (self.on_event)(Event::Progress {
                        downloaded,
                        total: Some(estimate(items, state).max(downloaded)),
                        connections: workers.len(),
                    });
                    pacer.tick(fetcher.received.load(Ordering::Relaxed), workers.len());

                    if let Some(task) = saving.take_if(|t| t.is_finished()) {
                        task.await.expect("saving does not panic")?;
                    }
                    if saving.is_none() && saved.elapsed() >= SAVE_EVERY {
                        saved = Instant::now();
                        *saving = Some(tokio::spawn(save(outputs, files, state.clone())));
                    }
                }
            }
        }
        Ok(())
    }
}

/// Persists progress, syncing the data before the state that vouches for it.
fn save(
    outputs: &[Output],
    files: &Files,
    state: State,
) -> impl Future<Output = Result<(), Error>> + use<> {
    let files = files.clone();
    let tracks: Vec<_> = outputs
        .iter()
        .map(|o| (o.file.clone(), o.path.clone()))
        .collect();
    async move {
        for (file, path) in &tracks {
            sync(file, path).await?;
        }
        spawn_blocking(move || files.save(&state))
            .await
            .expect("saving does not panic")
    }
}

struct Fetcher {
    client: Client,
    received: AtomicU64,
    keys: Mutex<HashMap<Url, [u8; 16]>>,
}

impl Fetcher {
    async fn work(self: Arc<Self>, index: usize, segment: Segment) -> Fetched {
        let mut data = Vec::new();
        let result = self.get(&segment.url, segment.range, &mut data).await;
        let got_data = !data.is_empty();
        let result = match (result, &segment.key) {
            (Ok(()), Some(key)) => self.decrypt(data, key).await,
            (Ok(()), None) => Ok(data),
            (Err(failure), _) => Err(failure),
        };
        (index, got_data, result.map(without_id3))
    }

    async fn get(
        &self,
        url: &Url,
        range: Option<(u64, u64)>,
        data: &mut Vec<u8>,
    ) -> Result<(), Failure> {
        let mut request = self.client.get(url.clone());
        if let Some((start, end)) = range {
            request = request.header(header::RANGE, format!("bytes={start}-{}", end - 1));
        }
        let mut response = request.send().await?;
        let (status, headers) = (response.status(), response.headers());
        if !status.is_success() {
            return Err(Failure::from_status(status, headers));
        }
        if let Some((start, _)) = range {
            let partial = status == StatusCode::PARTIAL_CONTENT;
            if !partial || content_range(headers).is_none_or(|r| r.start != start) {
                return Err(
                    Error::Unsupported("the server does not allow partial requests").into(),
                );
            }
        }
        while let Some(chunk) = response.chunk().await? {
            let len = chunk.len();
            self.received.fetch_add(len as u64, Ordering::Relaxed);
            data.extend_from_slice(&chunk);
            if data.len() > MAX_SEGMENT {
                return Err(Error::Unsupported("the stream has pieces that are too large").into());
            }
        }
        if range.is_some_and(|(start, end)| data.len() as u64 != end - start) {
            return Err(Failure::Network("the connection closed early".into()));
        }
        Ok(())
    }

    async fn decrypt(&self, mut data: Vec<u8>, key: &SegmentKey) -> Result<Vec<u8>, Failure> {
        const INVALID: Error = Error::Unsupported("the stream could not be decrypted");
        let cached = self
            .keys
            .lock()
            .expect("never panics")
            .get(&key.url)
            .copied();
        let secret = match cached {
            Some(secret) => secret,
            None => {
                let mut body = Vec::new();
                self.get(&key.url, None, &mut body).await?;
                let secret = body.try_into().map_err(|_| INVALID)?;
                let mut keys = self.keys.lock().expect("never panics");
                keys.insert(key.url.clone(), secret);
                secret
            }
        };
        let iv = key.iv;
        spawn_blocking(move || {
            let cipher = cbc::Decryptor::<aes::Aes128>::new(&secret.into(), &iv.into());
            let len = cipher
                .decrypt_padded::<Pkcs7>(&mut data)
                .map_err(|_| INVALID)?
                .len();
            data.truncate(len);
            Ok(data)
        })
        .await
        .expect("decrypting does not panic")
    }
}

/// Raw audio segments start with a tag that would be noise once joined.
fn without_id3(mut data: Vec<u8>) -> Vec<u8> {
    if data.starts_with(b"ID3") && data.len() > 10 {
        let size = data[6..10]
            .iter()
            .fold(0, |n, b| n << 7 | usize::from(b & 0x7F));
        data.drain(..(size + 10).min(data.len()));
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(track: usize, weight: f64) -> Item {
        Item {
            identity: None,
            track,
            segment: Segment {
                url: Url::parse("https://x.io/a?sig=1").unwrap(),
                range: None,
                seconds: 1.0,
                key: None,
                optional: false,
            },
            weight,
        }
    }

    #[test]
    fn estimates_correct_themselves() {
        let items = [item(0, 100.0), item(0, 100.0), item(1, 10.0)];
        let mut state = State {
            version: VERSION,
            url: String::new(),
            fingerprint: String::new(),
            done: 0,
            sizes: vec![0, 0],
        };
        assert_eq!(estimate(&items, &state), 210);
        state.done = 1;
        state.sizes[0] = 50;
        assert_eq!(estimate(&items, &state), 110);
    }

    #[test]
    fn fingerprint_ignores_signatures() {
        let a = item(0, 1.0);
        let mut b = item(0, 2.0);
        b.segment.url = Url::parse("https://x.io/a?sig=2").unwrap();
        assert_eq!(fingerprint(&[a]), fingerprint(std::slice::from_ref(&b)));
        b.segment.range = Some((0, 1));
        assert_ne!(fingerprint(&[item(0, 1.0)]), fingerprint(&[b]));
    }

    #[test]
    fn strips_id3() {
        let tagged = b"ID3\x04\0\0\0\0\0\x02xxAUDIO".to_vec();
        assert_eq!(without_id3(tagged), b"AUDIO");
        assert_eq!(without_id3(b"plain".to_vec()), b"plain");
    }
}
