//! End-to-end behavior of the engine against a local server.

mod support;

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::Duration;

use okmp4_core::{Error, Event, Notice, Options, Outcome, download};
use sha2::{Digest, Sha256};
use support::{Behavior, Server, video};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

const MB: usize = 1024 * 1024;

fn options(dir: &TempDir) -> Options {
    Options {
        output: Some(dir.path().to_owned()),
        retry_delay: Duration::from_millis(10),
        timeout: Duration::from_secs(5),
        site_extractor: okmp4_core::SiteExtractor::Off,
        ..Options::default()
    }
}

struct Run {
    result: Result<Outcome, Error>,
    events: Vec<Event>,
}

impl Run {
    fn resumed(&self) -> u64 {
        self.events
            .iter()
            .find_map(|e| match e {
                Event::Started { resumed, .. } => Some(*resumed),
                _ => None,
            })
            .expect("the download started")
    }

    fn restarted(&self) -> bool {
        self.events.contains(&Event::Notice(Notice::Restarted))
    }
}

async fn run(url: &str, options: &Options) -> Run {
    run_until(url, options, u64::MAX).await
}

/// Cancels once this many bytes are on disk.
async fn run_until(url: &str, options: &Options, stop_at: u64) -> Run {
    let cancel = CancellationToken::new();
    let events = Mutex::new(Vec::new());
    let link = match url.parse() {
        Ok(link) => link,
        Err(e) => {
            return Run {
                result: Err(e),
                events: Vec::new(),
            };
        }
    };
    let result = download(&link, options, &cancel, |e| {
        if matches!(e, Event::Progress { downloaded, .. } if downloaded >= stop_at) {
            cancel.cancel();
        }
        events.lock().unwrap().push(e);
    })
    .await;
    Run {
        result,
        events: events.into_inner().unwrap(),
    }
}

fn assert_same(path: &Path, expected: &[u8]) {
    let actual = std::fs::read(path).unwrap();
    assert_eq!(actual.len(), expected.len());
    assert_eq!(Sha256::digest(&actual), Sha256::digest(expected));
}

fn files(dir: &TempDir) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread")]
async fn parallel_download_is_identical() {
    let body = video(40 * MB + 12345);
    let server = Server::start(Behavior::new(body.clone())).await;
    let dir = tempfile::tempdir().unwrap();
    let r = run(&server.url("/redirect/clips/a.mp4?t=1"), &options(&dir)).await;
    let done = r.result.unwrap();
    assert_eq!(done.size, body.len() as u64);
    assert_same(&done.path, &body);
    assert_eq!(files(&dir), ["a.mp4"]);
    assert!(server.stats.transfers.load(Ordering::SeqCst) >= 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn interrupted_download_resumes() {
    let body = video(12 * MB);
    let mut b = Behavior::new(body.clone());
    b.rate = Some(3 * MB);
    let server = Server::start(b).await;
    let dir = tempfile::tempdir().unwrap();
    let url = server.url("/a.mp4");

    let r = run_until(&url, &options(&dir), 4 * MB as u64).await;
    assert!(matches!(r.result, Err(Error::Cancelled)));
    assert_eq!(files(&dir), ["a.mp4.okmp4.json", "a.mp4.okmp4.part"]);

    server.change(|b| b.rate = None);
    server.stats.bytes.store(0, Ordering::SeqCst);
    let r = run(&url, &options(&dir)).await;
    let resumed = r.resumed();
    assert!(resumed >= 4 * MB as u64);
    assert_same(&r.result.unwrap().path, &body);
    assert_eq!(files(&dir), ["a.mp4"]);
    // It does not start over. Splitting a segment discards the bytes already in
    // flight, so the exact amount varies.
    let sent = server.stats.bytes.load(Ordering::SeqCst);
    assert!(sent < body.len() - 2 * MB, "sent {sent}");
}

#[tokio::test(flavor = "multi_thread")]
async fn survives_cut_connections() {
    let body = video(20 * MB);
    let mut b = Behavior::new(body.clone());
    b.cuts = 12;
    b.cut_after = 700_000;
    let server = Server::start(b).await;
    let dir = tempfile::tempdir().unwrap();
    let r = run(&server.url("/a.mp4"), &options(&dir)).await;
    assert_same(&r.result.unwrap().path, &body);
    assert!(
        r.events
            .iter()
            .any(|e| matches!(e, Event::Notice(Notice::Retrying { .. })))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn backs_off_when_throttled() {
    let body = video(8 * MB);
    let mut b = Behavior::new(body.clone());
    b.rejections = 6;
    b.reject_with = "429 Too Many Requests";
    let server = Server::start(b).await;
    let dir = tempfile::tempdir().unwrap();
    let r = run(&server.url("/a.mp4"), &options(&dir)).await;
    assert_same(&r.result.unwrap().path, &body);
}

#[tokio::test(flavor = "multi_thread")]
async fn adapts_to_a_connection_limit() {
    let body = video(12 * MB);
    let mut b = Behavior::new(body.clone());
    b.rate = Some(4 * MB);
    b.max_transfers = 2;
    b.reject_with = "403 Forbidden";
    let server = Server::start(b).await;
    let dir = tempfile::tempdir().unwrap();
    let r = run(&server.url("/a.mp4"), &options(&dir)).await;
    assert_same(&r.result.unwrap().path, &body);
}

#[tokio::test(flavor = "multi_thread")]
async fn uses_more_connections_when_they_help() {
    let body = video(32 * MB);
    let mut b = Behavior::new(body.clone());
    b.rate = Some(MB);
    let server = Server::start(b).await;
    let dir = tempfile::tempdir().unwrap();
    let r = run(&server.url("/a.mp4"), &options(&dir)).await;
    assert_same(&r.result.unwrap().path, &body);
    assert!(server.stats.peak.load(Ordering::SeqCst) > 8);
}

#[tokio::test(flavor = "multi_thread")]
async fn restarts_when_the_file_changed_between_runs() {
    let mut b = Behavior::new(video(12 * MB));
    b.rate = Some(3 * MB);
    let server = Server::start(b).await;
    let dir = tempfile::tempdir().unwrap();
    let url = server.url("/a.mp4");
    let r = run_until(&url, &options(&dir), 2 * MB as u64).await;
    assert!(r.result.is_err());

    let mut new = video(12 * MB);
    new[100..].reverse();
    server.change(|b| {
        *b = Behavior::new(new.clone());
        b.etag = Some("\"v2\"".into());
    });
    let r = run(&url, &options(&dir)).await;
    assert!(r.restarted());
    assert_eq!(r.resumed(), 0);
    assert_same(&r.result.unwrap().path, &new);
}

#[tokio::test(flavor = "multi_thread")]
async fn never_mixes_versions_when_the_file_changes_midway() {
    let mut b = Behavior::new(video(12 * MB));
    b.rate = Some(3 * MB);
    b.cuts = 8;
    b.cut_after = MB;
    let server = Server::start(b).await;
    let mut new = video(12 * MB);
    new[100..].reverse();
    let dir = tempfile::tempdir().unwrap();
    let (url, options) = (server.url("/a.mp4"), options(&dir));
    let (r, ()) = tokio::join!(run(&url, &options), async {
        tokio::time::sleep(Duration::from_millis(150)).await;
        server.change(|b| {
            *b = Behavior::new(new.clone());
            b.etag = Some("\"v2\"".into());
        });
    });
    assert!(r.restarted());
    assert_same(&r.result.unwrap().path, &new);
}

#[tokio::test(flavor = "multi_thread")]
async fn works_without_ranges() {
    let body = video(5 * MB);
    for length in [true, false] {
        let mut b = Behavior::new(body.clone());
        b.ranges = false;
        b.length = length;
        b.cuts = 1;
        b.cut_after = MB;
        let server = Server::start(b).await;
        let dir = tempfile::tempdir().unwrap();
        let r = run(&server.url("/a.mp4"), &options(&dir)).await;
        assert_same(&r.result.unwrap().path, &body);
        assert_eq!(files(&dir), ["a.mp4"]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_without_ranges_leaves_nothing_behind() {
    let mut b = Behavior::new(video(5 * MB));
    b.ranges = false;
    b.rate = Some(2 * MB);
    let server = Server::start(b).await;
    let dir = tempfile::tempdir().unwrap();
    let r = run_until(&server.url("/a.mp4"), &options(&dir), 1).await;
    assert!(matches!(r.result, Err(Error::Cancelled)));
    assert!(files(&dir).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn gives_up_and_keeps_progress() {
    let body = video(32 * MB);
    let mut b = Behavior::new(body.clone());
    b.cuts = 8;
    b.cut_after = MB;
    b.rejections = usize::MAX;
    let server = Server::start(b).await;
    let dir = tempfile::tempdir().unwrap();
    let url = server.url("/a.mp4");
    let mut o = options(&dir);
    o.retries = 2;
    let r = run(&url, &o).await;
    assert!(
        matches!(r.result, Err(Error::Status { status: 503 })),
        "{:?}",
        r.result
    );
    server.change(|b| b.rejections = 0);
    let r = run(&url, &options(&dir)).await;
    assert!(r.resumed() > 0);
    assert_same(&r.result.unwrap().path, &body);
}

#[tokio::test(flavor = "multi_thread")]
async fn never_overwrites_without_permission() {
    let body = video(MB);
    let server = Server::start(Behavior::new(body.clone())).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.mp4");
    std::fs::write(&path, "mine").unwrap();
    let mut o = options(&dir);
    let r = run(&server.url("/a.mp4"), &o).await;
    assert!(matches!(r.result, Err(Error::AlreadyExists(_))));
    assert_eq!(std::fs::read(&path).unwrap(), b"mine");
    assert_eq!(files(&dir), ["a.mp4"]);

    o.force = true;
    run(&server.url("/a.mp4"), &o).await.result.unwrap();
    assert_same(&path, &body);
}

#[tokio::test(flavor = "multi_thread")]
async fn keeps_an_unfinished_download_from_another_link() {
    let mut b = Behavior::new(video(12 * MB));
    b.rate = Some(3 * MB);
    let server = Server::start(b).await;
    let dir = tempfile::tempdir().unwrap();
    run_until(&server.url("/one/a.mp4"), &options(&dir), 1).await;
    let r = run(&server.url("/two/a.mp4"), &options(&dir)).await;
    assert!(matches!(r.result, Err(Error::PartialConflict(_))));
}

#[tokio::test(flavor = "multi_thread")]
async fn rejects_what_is_not_a_video() {
    let dir = tempfile::tempdir().unwrap();
    for (body, kind) in [
        ("<!doctype html><html><p>Hi</p>", "text/html"),
        ("PK\x03\x04", "application/zip"),
    ] {
        let mut b = Behavior::new(body.into());
        b.content_type = kind;
        let server = Server::start(b).await;
        let r = run(&server.url("/a.mp4"), &options(&dir)).await;
        assert!(matches!(r.result, Err(Error::Unsupported(_))), "{kind}");
    }
    let r = run("ftp://x.io/a.mp4", &options(&dir)).await;
    assert!(matches!(r.result, Err(Error::InvalidUrl(_))));
    assert!(files(&dir).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn handles_tiny_files() {
    for size in [1, 12, 4096, 4097] {
        let body = video(size);
        let server = Server::start(Behavior::new(body.clone())).await;
        let dir = tempfile::tempdir().unwrap();
        let r = run(&server.url("/a.mp4"), &options(&dir)).await;
        assert_same(&r.result.unwrap().path, &body);
    }
}
