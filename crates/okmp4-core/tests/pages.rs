//! Web pages that show videos.

mod support;

use std::path::Path;
use std::time::Duration;

use okmp4_core::{Error, Listing, Options, PageVideo, download, list};
use support::{Behavior, Server, video};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

/// Serves the pages given, plus two videos that refuse direct visits.
async fn setup(pages: &[(&str, &str)]) -> (TempDir, Server) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("small.mp4"), video(10_000)).unwrap();
    std::fs::write(dir.path().join("large.mp4"), video(3_000_000)).unwrap();
    for (name, body) in pages {
        let text = format!("<!doctype html>{body}");
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    let mut behavior = Behavior::new(Vec::new());
    behavior.directory = Some(dir.path().to_owned());
    behavior.content_type = "application/octet-stream";
    behavior.needs_referer = true;
    (dir, Server::start(behavior).await)
}

fn options(out: &Path) -> Options {
    Options {
        output: Some(out.to_owned()),
        retry_delay: Duration::from_millis(10),
        ..Options::default()
    }
}

async fn videos(url: &str) -> Result<Vec<PageVideo>, Error> {
    let options = Options::default();
    let link = url.parse()?;
    match list(&link, &options, &CancellationToken::new(), |_| {}).await? {
        Listing::Page(videos) => Ok(videos),
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn takes_the_best_version_and_the_title() {
    let page = "<title>My clip: part 1/2</title><video><source src=small.mp4>\
                <source src='/large.mp4?sig=1'></video><script>x('gone.mp4')</script>";
    let (dir, server) = setup(&[("watch", page)]).await;
    let direct = server.url("/large.mp4").parse().unwrap();
    let out = tempfile::tempdir().unwrap();
    let options = options(out.path());
    let cancel = CancellationToken::new();
    let refused = download(&direct, &options, &cancel, |_| {}).await;
    assert!(matches!(refused, Err(Error::Status { status: 403 })));

    let link = server.url("/watch").parse().unwrap();
    let done = download(&link, &options, &cancel, |_| {}).await.unwrap();
    let name = done.path.file_name().unwrap().to_str().unwrap();
    assert_eq!(name, "My clip: part 1_2.mp4");
    let expected = std::fs::read(dir.path().join("large.mp4")).unwrap();
    assert!(std::fs::read(&done.path).unwrap() == expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn separates_the_main_video_from_previews() {
    let page = "<title>Main</title><script>f('180P_225K_1111.mp4','240P_1000K_2222.mp4',\
                '720P_4000K_2222.mp4','180P_225K_3333.mp4')</script>";
    let (dir, server) = setup(&[("page", page)]).await;
    for name in [
        "180P_225K_1111",
        "240P_1000K_2222",
        "720P_4000K_2222",
        "180P_225K_3333",
    ] {
        let path = dir.path().join(format!("{name}.mp4"));
        std::fs::copy(dir.path().join("small.mp4"), path).unwrap();
    }
    let found = videos(&server.url("/page")).await.unwrap();
    let summary: Vec<_> = found
        .iter()
        .map(|v| (v.name.as_str(), v.main, v.selected))
        .collect();
    let expected = [
        ("Main (720p).mp4", true, true),
        ("Main (240p).mp4", true, false),
        ("Main - 180P_225K_1111.mp4", false, false),
        ("Main - 180P_225K_3333.mp4", false, false),
    ];
    assert_eq!(summary, expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn insists_when_the_server_is_busy() {
    let page = "<title>Busy</title><video src=small.mp4></video>";
    let (_dir, server) = setup(&[("page", page)]).await;
    server.behavior.lock().unwrap().rejections = 2;
    let found = videos(&server.url("/page")).await.unwrap();
    assert_eq!(found.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn lists_every_video_that_works() {
    let page = "<title>Two</title><video src=small.mp4></video><video src=missing.mp4></video>\
                <a href='large.mp4'>Get it</a>";
    let (_dir, server) = setup(&[("page", page)]).await;
    let found = videos(&server.url("/page")).await.unwrap();
    let summary: Vec<_> = found.iter().map(|v| (v.size, v.selected)).collect();
    assert_eq!(summary, [(Some(10_000), true), (Some(3_000_000), false)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn looks_inside_embedded_players() {
    let (_dir, server) = setup(&[
        ("page", "<title>Outer</title><iframe src=player></iframe>"),
        (
            "player",
            "<title>Player</title><script>f({src:\"small.mp4\"})</script>",
        ),
    ])
    .await;
    let found = videos(&server.url("/page")).await.unwrap();
    let names: Vec<_> = found.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, ["Outer.mp4"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn explains_why_nothing_was_found() {
    let (_dir, server) = setup(&[
        ("empty", "<p>Hello</p>"),
        ("broken", "<video src=missing.mp4></video>"),
        (
            "tube",
            "<iframe src='https://www.youtube.com/embed/1'></iframe>",
        ),
        (
            "loop",
            "<iframe src=loop></iframe><iframe src=loop2></iframe>",
        ),
        ("loop2", "<iframe src=loop></iframe>"),
    ])
    .await;
    for (path, reason) in [
        ("/empty", "no video was found"),
        ("/broken", "none of them can be downloaded"),
        ("/tube", "such as YouTube"),
        ("/loop", "no video was found"),
    ] {
        let error = videos(&server.url(path)).await.unwrap_err();
        assert!(matches!(error, Error::Unsupported(_)));
        assert!(error.to_string().contains(reason), "{path}: {error}");
    }
}
