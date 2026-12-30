//! Streams, from the manifest to the final file.
//!
//! These tests create real streams with ffmpeg, so they are ignored by default:
//! `cargo test -- --include-ignored`.

mod support;

use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;

use okmp4_core::{Error, Event, Listing, Options, Outcome, Preferences, download, list};
use support::{Behavior, Server};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

const SECONDS: &str = "12";

fn ffmpeg(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("ffmpeg")
        .current_dir(dir)
        .args(["-nostdin", "-hide_banner", "-v", "error", "-y"])
        .args(args)
        .output()
        .expect("ffmpeg is installed");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success() && errors.is_empty(), "{errors}");
    String::from_utf8(output.stdout).unwrap()
}

/// A source with recognizable frames and sound, and a server for its folder.
async fn setup() -> (TempDir, Server) {
    let dir = tempfile::tempdir().unwrap();
    let video = format!("testsrc2=size=640x360:rate=25:duration={SECONDS}");
    let audio = format!("sine=frequency=440:beep_factor=4:duration={SECONDS}");
    let mut args = vec!["-f", "lavfi", "-i", &video, "-f", "lavfi", "-i", &audio];
    args.extend([
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-g",
        "25",
        "-pix_fmt",
    ]);
    args.extend(["yuv420p", "-c:a", "aac", "-shortest", "source.mp4"]);
    ffmpeg(dir.path(), &args);
    let mut behavior = Behavior::new(Vec::new());
    behavior.directory = Some(dir.path().to_owned());
    behavior.content_type = "application/octet-stream";
    (dir, Server::start(behavior).await)
}

/// Hash of the decoded picture, or of the audio packets. Decoded audio differs
/// even when nothing is lost, because containers trim its start differently.
fn hash(path: &Path, stream: &str) -> String {
    let path = path.to_str().unwrap();
    let mut args = vec!["-i", path, "-map", stream];
    if stream.contains('a') {
        args.extend(["-c", "copy"]);
    }
    args.extend(["-f", "hash", "-"]);
    ffmpeg(Path::new("."), &args)
}

/// Presentation time of the first packet, in seconds.
fn start(path: &Path, stream: &str) -> f64 {
    let path = path.to_str().unwrap();
    let mut args = vec!["-copyts", "-i", path, "-map", stream, "-c", "copy"];
    args.extend(["-frames", "1", "-f", "framecrc", "-"]);
    let text = ffmpeg(Path::new("."), &args);
    let base = text.lines().find_map(|l| l.strip_prefix("#tb 0: 1/"));
    let packet = text.lines().find(|l| !l.starts_with('#')).unwrap();
    let pts: f64 = packet.split(',').nth(2).unwrap().trim().parse().unwrap();
    pts / base.unwrap().parse::<f64>().unwrap()
}

fn assert_same_content(actual: &Path, expected: &Path) {
    for stream in ["0:v:0", "0:a:0"] {
        assert_eq!(hash(actual, stream), hash(expected, stream), "{stream}");
    }
    let offset = |path| start(path, "0:v:0") - start(path, "0:a:0");
    let drift = offset(actual) - offset(expected);
    assert!(drift.abs() < 0.005, "out of sync by {drift} s");
}

fn options(out: &TempDir) -> Options {
    Options {
        output: Some(out.path().to_owned()),
        retry_delay: Duration::from_millis(10),
        timeout: Duration::from_secs(5),
        site_extractor: okmp4_core::SiteExtractor::Off,
        ..Options::default()
    }
}

async fn run(url: &str, options: &Options, stop_at: u64) -> (Result<Outcome, Error>, Vec<Event>) {
    let cancel = CancellationToken::new();
    let events = Mutex::new(Vec::new());
    let link = match url.parse() {
        Ok(link) => link,
        Err(e) => return (Err(e), Vec::new()),
    };
    let result = download(&link, options, &cancel, |e| {
        if matches!(e, Event::Progress { downloaded, .. } if downloaded >= stop_at) {
            cancel.cancel();
        }
        events.lock().unwrap().push(e);
    })
    .await;
    (result, events.into_inner().unwrap())
}

async fn get(url: &str, options: &Options) -> Outcome {
    run(url, options, u64::MAX).await.0.unwrap()
}

fn names(dir: &TempDir) -> Vec<String> {
    let entries = std::fs::read_dir(dir.path()).unwrap();
    let mut names: Vec<_> = entries
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

const HLS: [&str; 6] = ["-f", "hls", "-hls_time", "2", "-hls_playlist_type", "vod"];

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs ffmpeg"]
async fn hls_with_transport_segments() {
    let (dir, server) = setup().await;
    let mut args = vec!["-i", "source.mp4", "-c", "copy"];
    args.extend(HLS);
    args.push("clip.m3u8");
    ffmpeg(dir.path(), &args);
    let out = tempfile::tempdir().unwrap();
    server.change(|b| (b.cuts, b.cut_after) = (5, 1000));
    let done = get(&server.url("/clip.m3u8"), &options(&out)).await;
    assert_eq!(names(&out), ["clip.mp4"]);
    assert_same_content(&done.path, &dir.path().join("source.mp4"));

    let mut o = options(&out);
    o.preferences.audio_only = true;
    let audio = get(&server.url("/clip.m3u8"), &o).await;
    assert_eq!(names(&out), ["clip.m4a", "clip.mp4"]);
    assert_eq!(hash(&audio.path, "0:a:0"), hash(&done.path, "0:a:0"));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs ffmpeg"]
async fn hls_encrypted_with_aes_128() {
    let (dir, server) = setup().await;
    std::fs::write(dir.path().join("secret.key"), *b"0123456789abcdef").unwrap();
    std::fs::write(dir.path().join("info"), "secret.key\nsecret.key\n").unwrap();
    let mut args = vec!["-i", "source.mp4", "-c", "copy"];
    args.extend(HLS);
    args.extend(["-hls_key_info_file", "info", "clip.m3u8"]);
    ffmpeg(dir.path(), &args);
    let out = tempfile::tempdir().unwrap();
    let done = get(&server.url("/clip.m3u8"), &options(&out)).await;
    assert_same_content(&done.path, &dir.path().join("source.mp4"));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs ffmpeg"]
async fn hls_with_separate_audio_resumes() {
    let (dir, server) = setup().await;
    let mut args = vec![
        "-i",
        "source.mp4",
        "-map",
        "0:v",
        "-map",
        "0:a",
        "-c",
        "copy",
    ];
    args.extend(HLS);
    args.extend([
        "-hls_segment_type",
        "fmp4",
        "-hls_fmp4_init_filename",
        "init_%v.mp4",
    ]);
    args.extend(["-master_pl_name", "master.m3u8", "-var_stream_map"]);
    args.extend(["v:0,agroup:a a:0,agroup:a", "part_%v.m3u8"]);
    ffmpeg(dir.path(), &args);
    let out = tempfile::tempdir().unwrap();
    let url = server.url("/master.m3u8");

    server.change(|b| b.rate = Some(300_000));
    let mut slow = options(&out);
    slow.connections = 2;
    let (result, _) = run(&url, &slow, 400_000).await;
    assert!(matches!(result, Err(Error::Cancelled)));
    assert!(names(&out).contains(&"video.mp4.okmp4.json".to_owned()));

    server.change(|b| b.rate = None);
    let (result, events) = run(&url, &options(&out), u64::MAX).await;
    let resumed = events.iter().find_map(|e| match e {
        Event::Started { resumed, .. } => Some(*resumed),
        _ => None,
    });
    assert!(resumed.unwrap() > 0);
    assert_same_content(&result.unwrap().path, &dir.path().join("source.mp4"));
    assert_eq!(names(&out), ["video.mp4"]);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs ffmpeg"]
async fn dash_with_several_qualities() {
    let (dir, server) = setup().await;
    let mut args = vec![
        "-i",
        "source.mp4",
        "-map",
        "0:v",
        "-map",
        "0:v",
        "-map",
        "0:a",
    ];
    args.extend([
        "-c",
        "copy",
        "-c:v:1",
        "libx264",
        "-preset",
        "ultrafast",
        "-s:v:1",
        "160x90",
    ]);
    args.extend(["-f", "dash", "-seg_duration", "2", "show.mpd"]);
    ffmpeg(dir.path(), &args);
    let url = server.url("/show.mpd");

    let out = tempfile::tempdir().unwrap();
    let done = get(&url, &options(&out)).await;
    assert_eq!(names(&out), ["show.mp4"]);
    assert_same_content(&done.path, &dir.path().join("source.mp4"));

    let mut o = options(&out);
    o.output = Some(out.path().join("small.mkv"));
    o.preferences = Preferences {
        max: Some(144),
        ..Preferences::default()
    };
    let small = get(&url, &o).await;
    assert_ne!(
        hash(&small.path, "0:v:0"),
        hash(&done.path, "0:v:0"),
        "the small version is another picture"
    );
    assert_eq!(hash(&small.path, "0:a:0"), hash(&done.path, "0:a:0"));

    let listing = list(&url.parse().unwrap(), &o, &CancellationToken::new(), |_| {}).await;
    let Ok(Listing::Stream(formats)) = listing else {
        panic!("{listing:?}")
    };
    let selected: Vec<_> = formats.iter().map(|f| (f.height, f.selected)).collect();
    assert_eq!(
        selected,
        [(Some(360), false), (Some(90), true), (None, true)]
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs ffmpeg"]
async fn dash_in_single_files() {
    let (dir, server) = setup().await;
    let mut args = vec!["-i", "source.mp4", "-c", "copy", "-f", "dash"];
    args.extend(["-single_file", "1", "-seg_duration", "2", "show.mpd"]);
    ffmpeg(dir.path(), &args);
    let out = tempfile::tempdir().unwrap();
    let done = get(&server.url("/show.mpd"), &options(&out)).await;
    assert_same_content(&done.path, &dir.path().join("source.mp4"));
}

#[tokio::test(flavor = "multi_thread")]
async fn drm_is_reported_before_downloading() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-KEY:METHOD=SAMPLE-AES,\
        URI=\"skd://x\",KEYFORMAT=\"com.apple.streamingkeydelivery\"\n#EXTINF:4,\n1.ts\n\
        #EXT-X-ENDLIST\n";
    std::fs::write(dir.path().join("a.m3u8"), manifest).unwrap();
    let mut behavior = Behavior::new(Vec::new());
    behavior.directory = Some(dir.path().to_owned());
    let server = Server::start(behavior).await;
    let out = tempfile::tempdir().unwrap();
    let (result, _) = run(&server.url("/a.m3u8"), &options(&out), u64::MAX).await;
    assert!(matches!(result, Err(Error::Drm)), "{result:?}");
    assert!(names(&out).is_empty());
}
