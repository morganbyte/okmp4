//! Keeping only the sound of a video file.

mod support;

use std::fs;
use std::path::Path;

use okmp4_core::{Error, Options, Preferences, SiteExtractor, download};
use support::{Behavior, Server, video};
use tokio_util::sync::CancellationToken;

fn options(out: &Path) -> Options {
    Options {
        output: Some(out.join("")),
        preferences: Preferences {
            audio_only: true,
            ..Preferences::default()
        },
        site_extractor: SiteExtractor::Off,
        ..Options::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn refuses_before_downloading_what_it_cannot_split() {
    let mut body = video(3_000_000);
    body[..4].copy_from_slice(b"FLV\x01");
    let server = Server::start(Behavior::new(body)).await;
    let out = tempfile::tempdir().unwrap();
    let link = server.url("/old.flv").parse().unwrap();
    let cancel = CancellationToken::new();
    let result = download(&link, &options(out.path()), &cancel, |_| {}).await;
    assert!(matches!(result, Err(Error::Unsupported(_))), "{result:?}");
    assert_eq!(fs::read_dir(out.path()).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs ffmpeg"]
async fn keeps_only_the_sound_of_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("talk.mp4");
    let status = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i", "testsrc=d=2:s=320x240"])
        .args([
            "-f", "lavfi", "-i", "sine=d=2", "-c:v", "mpeg4", "-c:a", "aac",
        ])
        .arg(&source)
        .status()
        .unwrap();
    assert!(status.success());
    let body = fs::read(&source).unwrap();
    let whole = body.len() as u64;
    let server = Server::start(Behavior::new(body)).await;
    let out = tempfile::tempdir().unwrap();
    let link = server.url("/talk.mp4").parse().unwrap();
    let cancel = CancellationToken::new();
    let done = download(&link, &options(out.path()), &cancel, |_| {}).await;
    let done = done.unwrap();
    assert_eq!(done.path, out.path().join("talk.m4a"));
    assert!(done.size < whole);
    // The video was only needed on the way.
    assert_eq!(fs::read_dir(out.path()).unwrap().count(), 1);
}
