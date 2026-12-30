//! Updating our copy of yt-dlp. The releases in `releases/` are signed with a
//! key made for these tests.

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use okmp4_core::{
    Error, Event, Installed, Notice, Options, Releases, SiteExtractor, Updated, download, inspect,
    update,
};
use support::{Behavior, Server, video};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

/// An installed yt-dlp that no longer reads the site, and a server with the
/// given release.
async fn setup(release: &str) -> (TempDir, Server) {
    let dir = tempfile::tempdir().unwrap();
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/releases");
    for name in ["SHA2-256SUMS", "SHA2-256SUMS.sig", "yt-dlp_linux"] {
        fs::copy(from.join(release).join(name), dir.path().join(name)).unwrap();
    }
    let asset = dir.path().join("yt-dlp_linux");
    fs::copy(&asset, dir.path().join("yt-dlp_linux_aarch64")).unwrap();
    fs::write(dir.path().join("real.mp4"), video(10_000)).unwrap();
    fs::write(dir.path().join("watch"), "<!doctype html>").unwrap();
    fs::create_dir(dir.path().join("bin")).unwrap();
    let broken = dir.path().join("bin/yt-dlp-2026.12.12");
    fs::write(&broken, "#!/bin/sh\necho 'ERROR: changed' >&2\nexit 1\n").unwrap();
    fs::set_permissions(&broken, fs::Permissions::from_mode(0o755)).unwrap();

    let mut behavior = Behavior::new(Vec::new());
    behavior.directory = Some(dir.path().to_owned());
    behavior.content_type = "application/octet-stream";
    (dir, Server::start(behavior).await)
}

fn options(dir: &Path, server: &Server) -> Options {
    Options {
        output: Some(dir.join("out/")),
        retry_delay: Duration::from_millis(10),
        programs_dir: Some(dir.join("bin")),
        site_extractor: SiteExtractor::Managed(Releases {
            url: server.url("/"),
            key: include_str!("releases/key.asc").into(),
        }),
        ..Options::default()
    }
}

async fn run(options: &Options, server: &Server) -> (Result<PathBuf, Error>, Vec<Notice>) {
    let link = server.url("/watch").parse().unwrap();
    let notices = Mutex::new(Vec::new());
    let cancel = CancellationToken::new();
    let result = download(&link, options, &cancel, |event| {
        if let Event::Notice(notice) = event {
            notices.lock().unwrap().push(notice);
        }
    })
    .await;
    (result.map(|done| done.path), notices.into_inner().unwrap())
}

fn installed(dir: &Path) -> Vec<String> {
    let entries = fs::read_dir(dir.join("bin")).unwrap().flatten();
    let mut names: Vec<String> = entries
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread")]
async fn updates_a_broken_yt_dlp_and_tries_again() {
    let (dir, server) = setup("new").await;
    let options = options(dir.path(), &server);
    let (result, notices) = run(&options, &server).await;
    assert_eq!(result.unwrap(), dir.path().join("out/Updated.mp4"));
    assert_eq!(notices, [Notice::Updating]);
    assert_eq!(installed(dir.path()), ["yt-dlp-2027.01.02"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn refuses_a_list_that_its_authors_did_not_sign() {
    let (dir, server) = setup("new").await;
    let list = dir.path().join("SHA2-256SUMS");
    let changed = fs::read_to_string(&list).unwrap() + "\n";
    fs::write(&list, changed).unwrap();
    let (result, notices) = run(&options(dir.path(), &server), &server).await;
    assert!(matches!(result, Err(Error::Extraction(_))), "{result:?}");
    assert!(
        matches!(&notices[..], [Notice::UpdateFailed { reason }, ..] if reason.contains("signed")),
        "{notices:?}"
    );
    assert_eq!(installed(dir.path()), ["yt-dlp-2026.12.12"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn refuses_a_program_that_is_not_in_the_list() {
    let (dir, server) = setup("new").await;
    for name in ["yt-dlp_linux", "yt-dlp_linux_aarch64"] {
        fs::write(dir.path().join(name), "#!/bin/sh\n").unwrap();
    }
    let (result, _) = run(&options(dir.path(), &server), &server).await;
    assert!(matches!(result, Err(Error::Extraction(_))), "{result:?}");
    assert_eq!(installed(dir.path()), ["yt-dlp-2026.12.12"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn does_not_go_back_to_an_older_release() {
    let (dir, server) = setup("old").await;
    let (result, _) = run(&options(dir.path(), &server), &server).await;
    assert!(matches!(result, Err(Error::Extraction(_))), "{result:?}");
    assert_eq!(installed(dir.path()), ["yt-dlp-2026.12.12"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn does_not_update_without_permission() {
    let (dir, server) = setup("new").await;
    let mut options = options(dir.path(), &server);
    options.auto_install = false;
    let (result, notices) = run(&options, &server).await;
    assert!(matches!(result, Err(Error::Extraction(_))), "{result:?}");
    assert!(notices.is_empty(), "{notices:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn update_brings_our_copy_up_to_date_once() {
    let (dir, server) = setup("new").await;
    let options = options(dir.path(), &server);
    let cancel = CancellationToken::new();
    let first = update(&options, &cancel, |_| {}).await.unwrap();
    assert_eq!(first, Updated::To("2027.01.02".into()));
    let again = update(&options, &cancel, |_| {}).await.unwrap();
    assert_eq!(again, Updated::Current("2027.01.02".into()));

    let programs = inspect(&options).await;
    let found = programs.iter().find(|p| p.name == "yt-dlp").unwrap();
    // Unless this computer has its own, which then comes first.
    if !matches!(found.installed, Installed::System(_)) {
        assert_eq!(found.version.as_deref(), Some("2027.01.02"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn update_says_why_it_failed() {
    let (dir, server) = setup("new").await;
    fs::write(dir.path().join("SHA2-256SUMS.sig"), "nonsense").unwrap();
    let options = options(dir.path(), &server);
    let result = update(&options, &CancellationToken::new(), |_| {}).await;
    assert!(matches!(result, Err(Error::BadSignature(_))), "{result:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn discards_a_release_that_does_not_run() {
    let (dir, server) = setup("broken").await;
    let mut options = options(dir.path(), &server);
    options.site_extractor = SiteExtractor::Managed(Releases {
        url: server.url("/"),
        key: include_str!("releases/broken/key.asc").into(),
    });
    let result = update(&options, &CancellationToken::new(), |_| {}).await;
    assert!(matches!(result, Err(Error::BrokenProgram(_))), "{result:?}");
    assert_eq!(installed(dir.path()), ["yt-dlp-2026.12.12"]);
}
