//! Sites read through yt-dlp, played here by a script.

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use okmp4_core::{Error, Listing, Options, SiteExtractor, download, list};
use support::{Behavior, Server, video};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

/// A page with its own video, and another video that only yt-dlp points to.
async fn setup(page: &str) -> (TempDir, Server) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("preview.mp4"), video(10_000)).unwrap();
    fs::write(dir.path().join("real.mp4"), video(3_000_000)).unwrap();
    fs::write(dir.path().join("watch"), format!("<!doctype html>{page}")).unwrap();
    let mut behavior = Behavior::new(Vec::new());
    behavior.directory = Some(dir.path().to_owned());
    behavior.content_type = "application/octet-stream";
    behavior.needs_referer = true;
    (dir, Server::start(behavior).await)
}

/// A fake yt-dlp. `known` runs when it may only use specific extractors, and
/// `any` when the generic one is allowed.
fn options(dir: &Path, known: &str, any: &str) -> Options {
    let script = dir.join("yt-dlp");
    let text = format!(
        "#!/bin/sh\ncase \"$*\" in\n*default,-generic*)\n{known}\n;;\n*)\n{any}\n;;\nesac\n"
    );
    fs::write(&script, text).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    Options {
        output: Some(dir.join("out/")),
        retry_delay: Duration::from_millis(10),
        site_extractor: SiteExtractor::Program(script),
        ..Options::default()
    }
}

const UNSUPPORTED: &str = "echo 'ERROR: No suitable extractor found for URL x' >&2; exit 1";

fn answer(server: &Server) -> String {
    let url = server.url("/real.mp4");
    let referer = server.url("/");
    format!(
        "cat <<'END'\n{{\"id\":\"1\",\"title\":\"A talk: part 1\",\"formats\":[{{\"format_id\":\"22\",\
         \"url\":\"{url}\",\"protocol\":\"http\",\"vcodec\":\"avc1\",\"acodec\":\"mp4a.40.2\",\
         \"http_headers\":{{\"Referer\":\"{referer}\"}}}}]}}\nEND"
    )
}

async fn run(options: &Options, server: &Server) -> Result<(String, u64), Error> {
    let link = server.url("/watch").parse()?;
    let done = download(&link, options, &CancellationToken::new(), |_| {}).await?;
    let name = done
        .path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    Ok((name, done.size))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_known_site_wins_over_the_page() {
    let (dir, server) = setup("<video src=preview.mp4></video>").await;
    let options = options(dir.path(), &answer(&server), UNSUPPORTED);
    let done = run(&options, &server).await.unwrap();
    assert_eq!(done, ("A talk: part 1.mp4".to_owned(), 3_000_000));

    let link = server.url("/watch").parse().unwrap();
    let cancel = CancellationToken::new();
    let listing = list(&link, &options, &cancel, |_| {}).await.unwrap();
    assert!(matches!(listing, Listing::Stream(f) if f.len() == 1 && f[0].selected));
}

#[tokio::test(flavor = "multi_thread")]
async fn other_sites_are_read_as_pages() {
    let (dir, server) = setup("<title>Page</title><video src=preview.mp4></video>").await;
    let options = options(dir.path(), UNSUPPORTED, "exit 1");
    let done = run(&options, &server).await.unwrap();
    assert_eq!(done, ("Page - preview.mp4".to_owned(), 10_000));
}

#[tokio::test(flavor = "multi_thread")]
async fn yt_dlp_guesses_when_the_page_shows_nothing() {
    let (dir, server) = setup("<p>nothing here</p>").await;
    let options = options(dir.path(), UNSUPPORTED, &answer(&server));
    let done = run(&options, &server).await.unwrap();
    assert_eq!(done.1, 3_000_000);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_extractor_is_reported_without_addresses() {
    let (dir, server) = setup("<p>nothing here</p>").await;
    let broken = "echo 'ERROR: bad https://x.io/v?token=secret' >&2; exit 1";
    let options = options(dir.path(), broken, UNSUPPORTED);
    let error = run(&options, &server).await.unwrap_err();
    assert!(matches!(error, Error::Extraction(_)));
    assert!(!error.to_string().contains("secret"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_page_still_counts_when_the_extractor_is_broken() {
    let (dir, server) = setup("<video src=preview.mp4></video>").await;
    let options = options(dir.path(), "exit 1", "exit 1");
    assert_eq!(run(&options, &server).await.unwrap().1, 10_000);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs ffmpeg"]
async fn joins_separate_picture_and_sound() {
    let (dir, server) = setup("").await;
    let make = |args: &[&str], name: &str| {
        let status = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .args(args)
            .arg(dir.path().join(name))
            .status()
            .unwrap();
        assert!(status.success());
    };
    make(&["testsrc=d=1:s=64x64", "-c:v", "mpeg4"], "picture.mp4");
    make(&["sine=d=1", "-c:a", "aac"], "sound.m4a");
    let formats = format!(
        "{{\"title\":\"Joined\",\"formats\":[\
         {{\"url\":\"{}\",\"vcodec\":\"mp4v\",\"acodec\":\"none\",\"http_headers\":{{\"Referer\":\"{r}\"}}}},\
         {{\"url\":\"{}\",\"vcodec\":\"none\",\"acodec\":\"mp4a.40.2\"}}]}}",
        server.url("/picture.mp4"),
        server.url("/sound.m4a"),
        r = server.url("/"),
    );
    let options = options(dir.path(), &format!("echo '{formats}'"), UNSUPPORTED);
    let (name, size) = run(&options, &server).await.unwrap();
    assert_eq!(name, "Joined.mp4");
    assert!(size > 0);
}
