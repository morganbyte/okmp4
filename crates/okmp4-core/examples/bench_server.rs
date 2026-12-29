//! Serves a generated video for benchmarks and manual tests.
//!
//! Usage: `bench_server PORT SIZE_MB [RATE_MB_PER_CONNECTION] [LATENCY_MS]`

#[path = "../tests/support/mod.rs"]
mod support;

use std::time::Duration;

#[tokio::main]
async fn main() {
    let args: Vec<usize> = std::env::args()
        .skip(1)
        .map(|a| a.parse().expect("arguments are numbers"))
        .collect();
    let mb = 1024 * 1024;
    let mut behavior = support::Behavior::new(support::video(args[1] * mb));
    behavior.rate = args.get(2).filter(|r| **r > 0).map(|r| r * mb);
    behavior.latency = Duration::from_millis(args.get(3).copied().unwrap_or(0) as u64);
    let server = support::Server::bind(args[0] as u16, behavior).await;
    println!("{}", server.url("/video.mp4"));
    std::future::pending::<()>().await;
}
