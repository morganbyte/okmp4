//! Sites read through yt-dlp, played here by a script.

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use okmp4_core::{Error, Event, Listing, Notice, Options, SiteExtractor, download, list};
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

/// Like a site that only lets its own downloader in: the answer of `-J` lacks
/// the header that the server asks for, and a download writes the file.
fn refusing(server: &Server, download: &str) -> String {
    let url = server.url("/real.mp4");
    format!(
        "case \"$*\" in\n*--dump-single-json*)\ncat <<'END'\n{{\"id\":\"1\",\"title\":\"Locked\",\
         \"formats\":[{{\"format_id\":\"22\",\"url\":\"{url}\"}}]}}\nEND\n;;\n*)\n\
         while [ \"$1\" != -- ]; do\n\
         case \"$1\" in --paths) dir=${{2#home:}};; --format) format=$2;; esac\nshift\ndone\n\
         {download}\n;;\nesac"
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_download_is_left_to_yt_dlp() {
    let (dir, server) = setup("").await;
    let fetch = "[ \"$format\" = '22/bv*+ba/b' ] || exit 1\n\
                 echo 'okmp4 4 8'\nprintf 'from yt-dlp' > \"$dir/video.webm\"";
    let script = refusing(&server, fetch);
    let options = options(dir.path(), &script, &script);
    let link = server.url("/watch").parse().unwrap();
    let events = Mutex::new(Vec::new());
    let cancel = CancellationToken::new();
    let done = download(&link, &options, &cancel, |e| events.lock().unwrap().push(e));
    let done = done.await.unwrap();
    assert_eq!(done.path, dir.path().join("out/Locked.webm"));
    assert_eq!(fs::read(&done.path).unwrap(), b"from yt-dlp");
    // Nothing else is left behind.
    assert_eq!(fs::read_dir(dir.path().join("out")).unwrap().count(), 1);
    let events = events.into_inner().unwrap();
    assert!(events.iter().any(|e| matches!(
        e,
        Event::Notice(Notice::Delegated { reason }) if reason.contains("403")
    )));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Progress { downloaded: 4, .. }))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_delegation_keeps_what_yt_dlp_got() {
    let (dir, server) = setup("").await;
    let fetch = "echo half > \"$dir/video.mp4.part\"\n\
                 echo 'ERROR: HTTP Error 403 at https://x.io/v?token=secret' >&2\nexit 1";
    let script = refusing(&server, fetch);
    let options = options(dir.path(), &script, &script);
    let error = run(&options, &server).await.unwrap_err();
    assert!(matches!(error, Error::Downloader(_)), "{error}");
    assert!(!error.to_string().contains("secret"), "{error}");
    let kept = fs::read_dir(dir.path().join("out"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().join("video.mp4.part").exists())
        .count();
    assert_eq!(kept, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dead_connection_is_not_delegated() {
    let (dir, server) = setup("").await;
    let answer = "echo '{\"formats\":[{\"url\":\"http://127.0.0.1:9/v.mp4\"}]}'";
    let mut options = options(dir.path(), answer, UNSUPPORTED);
    options.retries = 1;
    let error = run(&options, &server).await.unwrap_err();
    assert!(matches!(error, Error::Network(_)), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs ffmpeg"]
async fn a_delegated_download_of_only_sound_drops_the_picture() {
    let (dir, server) = setup("").await;
    let whole = dir.path().join("whole.mp4");
    let status = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i", "testsrc=d=1:s=64x64"])
        .args([
            "-f", "lavfi", "-i", "sine=d=1", "-c:v", "mpeg4", "-c:a", "aac",
        ])
        .arg(&whole)
        .status()
        .unwrap();
    assert!(status.success());
    let fetch = format!("cp '{}' \"$dir/video.mp4\"", whole.display());
    let script = refusing(&server, &fetch);
    let mut options = options(dir.path(), &script, &script);
    options.preferences.audio_only = true;
    let (name, size) = run(&options, &server).await.unwrap();
    assert_eq!(name, "Locked.m4a");
    assert!(size < fs::metadata(&whole).unwrap().len());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_browser_session_is_given_to_yt_dlp() {
    // The page has a video of its own, which must not be taken instead.
    let (dir, server) = setup("<video src=preview.mp4></video>").await;
    let any = format!(
        "case \"$*\" in *'--cookies-from-browser firefox'*) ;; *) exit 1;; esac\n{}",
        answer(&server)
    );
    let mut options = options(dir.path(), UNSUPPORTED, &any);
    options.cookies_from_browser = Some("firefox".into());
    assert_eq!(run(&options, &server).await.unwrap().1, 3_000_000);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_browser_that_cannot_be_read_is_an_error() {
    let (dir, server) = setup("<video src=preview.mp4></video>").await;
    let broken = "echo 'ERROR: could not find firefox cookies database' >&2; exit 1";
    let mut options = options(dir.path(), broken, broken);
    options.cookies_from_browser = Some("firefox".into());
    let error = run(&options, &server).await.unwrap_err();
    assert!(error.to_string().contains("cookies database"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_site_that_refuses_the_first_request_is_still_asked_about() {
    let (dir, server) = setup("").await;
    // The server only gives this file to requests that come from a page.
    let link = server.url("/real.mp4").parse().unwrap();
    let cancel = CancellationToken::new();
    let known = options(dir.path(), &answer(&server), UNSUPPORTED);
    let done = download(&link, &known, &cancel, |_| {}).await.unwrap();
    assert_eq!(done.size, 3_000_000);

    let unknown = options(dir.path(), UNSUPPORTED, UNSUPPORTED);
    let result = download(&link, &unknown, &cancel, |_| {}).await;
    assert!(
        matches!(result, Err(Error::Status { status: 403 })),
        "{result:?}"
    );
}
