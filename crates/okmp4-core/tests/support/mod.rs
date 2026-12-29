//! A small HTTP server that misbehaves on demand.

#![allow(dead_code, missing_docs)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

#[derive(Clone)]
pub struct Behavior {
    pub body: Arc<Vec<u8>>,
    /// Serve the files of this directory instead of `body`.
    pub directory: Option<PathBuf>,
    /// Answer 403 to requests for videos that do not come from a page.
    pub needs_referer: bool,
    pub ranges: bool,
    pub etag: Option<String>,
    pub content_type: &'static str,
    /// Bytes per second for each connection.
    pub rate: Option<usize>,
    /// Delay before each response.
    pub latency: Duration,
    /// Cut this many transfers after sending `cut_after` bytes.
    pub cuts: usize,
    pub cut_after: usize,
    /// After the cuts, answer this many transfers with the status and an empty body.
    pub rejections: usize,
    pub reject_with: &'static str,
    /// Reject transfers above this number of simultaneous ones.
    pub max_transfers: usize,
    /// Declare a size, or use chunked encoding.
    pub length: bool,
}

impl Behavior {
    pub fn new(body: Vec<u8>) -> Self {
        Self {
            body: Arc::new(body),
            directory: None,
            needs_referer: false,
            ranges: true,
            etag: Some("\"v1\"".into()),
            content_type: "video/mp4",
            rate: None,
            latency: Duration::ZERO,
            cuts: 0,
            cut_after: 0,
            rejections: 0,
            reject_with: "503 Service Unavailable",
            max_transfers: usize::MAX,
            length: true,
        }
    }
}

pub struct Server {
    pub port: u16,
    pub behavior: Arc<Mutex<Behavior>>,
    pub stats: Arc<Stats>,
}

#[derive(Default)]
pub struct Stats {
    pub transfers: AtomicUsize,
    pub peak: AtomicUsize,
    pub bytes: AtomicUsize,
    active: AtomicUsize,
}

impl Server {
    pub async fn start(behavior: Behavior) -> Self {
        Self::bind(0, behavior).await
    }

    pub async fn bind(port: u16, behavior: Behavior) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
        let server = Self {
            port: listener.local_addr().unwrap().port(),
            behavior: Arc::new(Mutex::new(behavior)),
            stats: Arc::default(),
        };
        let (behavior, stats) = (server.behavior.clone(), server.stats.clone());
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let (behavior, stats) = (behavior.clone(), stats.clone());
                // Clients hang up all the time. That is part of the tests.
                tokio::spawn(async move { serve(socket, &behavior, &stats).await.ok() });
            }
        });
        server
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    pub fn change(&self, f: impl FnOnce(&mut Behavior)) {
        f(&mut self.behavior.lock().unwrap());
    }
}

struct Active<'a>(&'a Stats);

impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn serve(
    socket: TcpStream,
    behavior: &Mutex<Behavior>,
    stats: &Stats,
) -> std::io::Result<()> {
    socket.set_nodelay(true)?;
    let mut socket = BufReader::new(socket);
    loop {
        let mut request = String::new();
        loop {
            let start = request.len();
            if socket.read_line(&mut request).await? == 0 {
                return Ok(());
            }
            if &request[start..] == "\r\n" {
                break;
            }
        }
        let header = |name: &str| {
            request.lines().find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.eq_ignore_ascii_case(name).then(|| v.trim().to_owned())
            })
        };
        let path = request.split(' ').nth(1).unwrap_or("/").to_owned();
        if let Some(to) = path.strip_prefix("/redirect") {
            let reply =
                format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\n\r\n");
            socket.write_all(reply.as_bytes()).await?;
            continue;
        }

        let mut b = behavior.lock().unwrap().clone();
        if let Some(directory) = &b.directory {
            let name = path.split('?').next().unwrap().trim_start_matches('/');
            let Ok(body) = std::fs::read(directory.join(name)) else {
                let reply = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n";
                socket.write_all(reply.as_bytes()).await?;
                continue;
            };
            let is_page = body.starts_with(b"<!doctype html>");
            if b.needs_referer && !is_page && header("referer").is_none() {
                let reply = "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n";
                socket.write_all(reply.as_bytes()).await?;
                continue;
            }
            b.body = Arc::new(body);
        }
        let total = b.body.len();
        let range = header("range").filter(|_| b.ranges).and_then(|r| {
            let (start, end) = r.strip_prefix("bytes=")?.split_once('-')?;
            let end = end.parse().map_or(total, |e: usize| (e + 1).min(total));
            Some((start.parse::<usize>().ok()?, end))
        });
        // The probe is not a transfer: it always works.
        let probe = header("range").is_some_and(|r| r == "bytes=0-4095");
        let current = header("if-range").is_none_or(|v| Some(v) == b.etag);
        let (status, start, end) = match range {
            Some((s, _)) if s >= total => ("416 Range Not Satisfiable", 0, 0),
            Some((s, e)) if current => ("206 Partial Content", s, e),
            _ => ("200 OK", 0, total),
        };
        tokio::time::sleep(b.latency).await;

        let active = stats.active.fetch_add(1, Ordering::SeqCst) + 1;
        let _active = Active(stats);
        let mut cut = None;
        if !probe {
            stats.transfers.fetch_add(1, Ordering::SeqCst);
            let reject = {
                let mut b = behavior.lock().unwrap();
                if b.cuts > 0 {
                    b.cuts -= 1;
                    cut = Some(b.cut_after);
                    false
                } else if b.rejections > 0 {
                    b.rejections -= 1;
                    true
                } else {
                    active > b.max_transfers
                }
            };
            if reject {
                let reply = format!("HTTP/1.1 {}\r\nContent-Length: 0\r\n\r\n", b.reject_with);
                socket.write_all(reply.as_bytes()).await?;
                continue;
            }
            stats.peak.fetch_max(active, Ordering::SeqCst);
        }

        let mut head = format!("HTTP/1.1 {status}\r\nContent-Type: {}\r\n", b.content_type);
        if b.length {
            head += &format!("Content-Length: {}\r\n", end - start);
        } else {
            head += "Transfer-Encoding: chunked\r\n";
        }
        if status.starts_with("206") {
            head += &format!("Content-Range: bytes {start}-{}/{total}\r\n", end - 1);
        }
        if let Some(etag) = &b.etag {
            head += &format!("ETag: {etag}\r\n");
        }
        socket.write_all((head + "\r\n").as_bytes()).await?;

        let limit = cut.map_or(end, |n| (start + n).min(end));
        // About 20 writes per second when the rate is limited.
        let step = b.rate.map_or(256 * 1024, |r| (r / 20).max(1));
        let began = tokio::time::Instant::now();
        let mut sent = 0;
        for piece in b.body[start..limit].chunks(step) {
            if !b.length {
                socket
                    .write_all(format!("{:x}\r\n", piece.len()).as_bytes())
                    .await?;
            }
            socket.write_all(piece).await?;
            if !b.length {
                socket.write_all(b"\r\n").await?;
            }
            sent += piece.len();
            stats.bytes.fetch_add(piece.len(), Ordering::Relaxed);
            if let Some(rate) = b.rate {
                let due = Duration::from_secs_f64(sent as f64 / rate as f64);
                tokio::time::sleep_until(began + due).await;
            }
        }
        if limit < end {
            socket.shutdown().await?;
            let _ = socket.read(&mut [0; 1]).await;
            return Ok(());
        }
        if !b.length {
            socket.write_all(b"0\r\n\r\n").await?;
        }
    }
}

/// Content that looks like an MP4 and where every position is recognizable.
pub fn video(len: usize) -> Vec<u8> {
    let mut x = 0x9E37_79B9_7F4A_7C15_u64;
    let mut body = Vec::with_capacity(len + 8);
    while body.len() < len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        body.extend_from_slice(&x.to_le_bytes());
    }
    body.truncate(len);
    if len >= 12 {
        body[..12].copy_from_slice(b"\0\0\0\x20ftypisom");
    }
    body
}
