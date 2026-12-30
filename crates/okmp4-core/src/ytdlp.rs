//! Asks yt-dlp where the video of a site is. okmp4 downloads it itself. See
//! docs/adr/0001.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use reqwest::Url;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

use crate::deps::in_path;
use crate::failure::Failure;
use crate::format::{Format, FormatKind, Segment, Source, Track, is_audio_codec};
use crate::job::Job;
use crate::update::Releases;
use crate::{Error, Event};

/// Which yt-dlp answers for the sites that hide their videos behind code.
#[derive(Debug, Clone, Default)]
pub enum SiteExtractor {
    /// The one in `PATH` or else a copy of our own.
    #[default]
    Auto,
    /// This program.
    Program(PathBuf),
    /// Only our own copy, updated from these releases.
    Managed(Releases),
    /// None: web pages are only read by okmp4.
    Off,
}

/// The descriptions of the largest videos have a few megabytes.
const MAX_ANSWER: u64 = 64 * 1024 * 1024;
const TIME_LIMIT: Duration = Duration::from_secs(120);
/// What a server may expect to see again. Nothing else is taken from yt-dlp.
const HEADERS: &[&str] = &[
    "user-agent",
    "accept",
    "accept-language",
    "referer",
    "origin",
    "sec-fetch-mode",
];

/// What yt-dlp found.
pub(crate) struct Extracted {
    pub title: String,
    /// Site and video, the same on every visit.
    pub identity: String,
    /// What yt-dlp calls each format.
    pub ids: Vec<String>,
    pub formats: Vec<Format>,
    /// Whether each format is a single file at one address.
    pub files: Vec<Option<Url>>,
    pub headers: HeaderMap,
    /// Cookies and the address they belong to.
    pub cookies: Vec<(String, Url)>,
}

#[derive(Deserialize)]
struct Answer {
    #[serde(rename = "_type")]
    kind: Option<String>,
    id: Option<String>,
    title: Option<String>,
    extractor_key: Option<String>,
    is_live: Option<bool>,
    formats: Option<Vec<Entry>>,
    /// Sites with one format describe it here.
    #[serde(flatten)]
    single: Entry,
}

#[derive(Deserialize, Default)]
struct Entry {
    format_id: Option<String>,
    url: Option<String>,
    protocol: Option<String>,
    ext: Option<String>,
    vcodec: Option<String>,
    acodec: Option<String>,
    width: Option<f64>,
    height: Option<f64>,
    fps: Option<f64>,
    tbr: Option<f64>,
    language: Option<String>,
    language_preference: Option<i64>,
    has_drm: Option<serde_json::Value>,
    fragments: Option<Vec<Fragment>>,
    fragment_base_url: Option<String>,
    http_headers: Option<std::collections::HashMap<String, String>>,
    cookies: Option<String>,
}

#[derive(Deserialize)]
struct Fragment {
    url: Option<String>,
    path: Option<String>,
    duration: Option<f64>,
}

fn web(text: &str) -> Option<Url> {
    let url = Url::parse(text).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

/// `None` means that the site is not one that yt-dlp knows.
fn read(answer: &[u8]) -> Result<Extracted, Error> {
    let unreadable = || Error::Extraction("its answer cannot be read".into());
    let mut answer: Answer = serde_json::from_slice(answer).map_err(|_| unreadable())?;
    if answer.kind.as_deref().is_some_and(|k| k != "video") {
        return Err(Error::Unsupported("playlists are not supported"));
    }
    if answer.is_live == Some(true) {
        return Err(Error::Unsupported("live videos are not supported"));
    }
    let identity = format!(
        "{} {}",
        answer.extractor_key.as_deref().unwrap_or_default(),
        answer.id.as_deref().unwrap_or_default()
    );
    let entries = match answer.formats.take() {
        Some(list) if !list.is_empty() => list,
        _ => vec![std::mem::take(&mut answer.single)],
    };

    let mut found = Extracted {
        title: answer.title.unwrap_or_default(),
        identity: identity.clone(),
        ids: Vec::new(),
        formats: Vec::new(),
        files: Vec::new(),
        headers: HeaderMap::new(),
        cookies: Vec::new(),
    };
    let ids: Vec<String> = entries.iter().filter_map(|e| e.format_id.clone()).collect();
    for entry in entries {
        // Compressed dynamic range is for quiet rooms, not for keeping.
        let original = entry
            .format_id
            .as_deref()
            .and_then(|id| id.strip_suffix("-drc"));
        if original.is_some_and(|o| ids.iter().any(|id| id == o)) {
            continue;
        }
        let Some((format, file)) = entry.format(&identity) else {
            continue;
        };
        if found.headers.is_empty() {
            for (name, value) in entry.http_headers.iter().flatten() {
                let name = name.to_ascii_lowercase();
                if HEADERS.contains(&name.as_str())
                    && let (Ok(name), Ok(value)) =
                        (name.parse::<HeaderName>(), HeaderValue::from_str(value))
                {
                    found.headers.insert(name, value);
                }
            }
        }
        if let (Some(text), Some(url)) = (&entry.cookies, entry.url.as_deref().and_then(web)) {
            found
                .cookies
                .extend(cookies(text).into_iter().map(|c| (c, url.clone())));
        }
        found.formats.push(format);
        found.files.push(file);
        found.ids.push(entry.format_id.unwrap_or_default());
    }
    found.prefer_files();
    if found.formats.is_empty() {
        return Err(Error::Unsupported(
            "the site only offers formats that okmp4 cannot download",
        ));
    }
    Ok(found)
}

impl Extracted {
    /// Drops the playlists that have the same picture or sound as a file.
    /// Playlists declare their peak bitrate, so they would win, and some sites
    /// refuse them halfway through.
    fn prefer_files(&mut self) {
        let listed = |f: &Format| matches!(f.source, Source::Playlist(_));
        let kept: Vec<bool> = self
            .formats
            .iter()
            .map(|a| {
                !listed(a)
                    || !self
                        .formats
                        .iter()
                        .any(|b| !listed(b) && b.kind == a.kind && b.quality() == a.quality())
            })
            .collect();
        let mut keep = kept.iter();
        self.formats.retain(|_| *keep.next().expect("same length"));
        let mut keep = kept.iter();
        self.ids.retain(|_| *keep.next().expect("same length"));
        let mut keep = kept.iter();
        self.files.retain(|_| *keep.next().expect("same length"));
    }
}

/// yt-dlp writes all the cookies in one line: `a=1; Domain=.x.io; b=2`.
fn cookies(text: &str) -> Vec<String> {
    let mut cookies: Vec<String> = Vec::new();
    for part in text.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let name = part.split('=').next().unwrap_or_default();
        let attribute = ["domain", "path", "expires", "secure", "max-age"]
            .iter()
            .any(|a| name.eq_ignore_ascii_case(a));
        match cookies.last_mut() {
            Some(cookie) if attribute => {
                cookie.push_str("; ");
                cookie.push_str(part);
            }
            _ => cookies.push(part.to_owned()),
        }
    }
    cookies
}

impl Entry {
    /// `None` if okmp4 cannot download it.
    fn format(&self, identity: &str) -> Option<(Format, Option<Url>)> {
        let codec = |c: &Option<String>| c.clone().filter(|c| c != "none");
        let (video, audio) = (codec(&self.vcodec), codec(&self.acodec));
        let kind = match (self.vcodec.as_deref(), self.acodec.as_deref()) {
            (Some("none"), Some("none")) => return None,
            (Some("none"), _) => FormatKind::Audio,
            (_, Some("none")) => FormatKind::Video,
            _ => FormatKind::Complete,
        };
        let url = web(self.url.as_deref()?)?;
        let identity = format!(
            "{identity} {}",
            self.format_id.as_deref().unwrap_or_default()
        );
        let segment = |url, seconds| Segment {
            url,
            range: None,
            seconds,
            key: None,
            optional: false,
        };
        let mut file = None;
        let source = match self.protocol.as_deref() {
            Some("m3u8" | "m3u8_native") => Source::Playlist(url),
            Some("http_dash_segments") => {
                let base = self.fragment_base_url.as_deref().and_then(web);
                let segments = self.fragments.as_ref()?.iter().map(|f| {
                    let url = match (&f.url, &f.path) {
                        (Some(url), _) => web(url),
                        (None, Some(path)) => {
                            base.as_ref()?.join(path).ok().and_then(|u| web(u.as_str()))
                        }
                        _ => None,
                    }?;
                    Some(segment(url, f.duration.unwrap_or_default()))
                });
                Source::Track(Track {
                    segments: segments.collect::<Option<_>>()?,
                    discontinuous: false,
                    identity: Some(identity),
                })
            }
            Some("http" | "https") | None => {
                file = Some(url.clone());
                Source::Track(Track {
                    segments: vec![segment(url, 0.0)],
                    discontinuous: false,
                    identity: Some(identity),
                })
            }
            _ => return None,
        };
        let size = |v: Option<f64>| v.filter(|v| *v >= 1.0).map(|v| v as u32);
        let mut codecs: Vec<String> = video.into_iter().chain(audio).collect();
        // Sites that do not name the codecs still tell the container.
        if codecs.is_empty() && self.ext.as_deref() == Some("webm") {
            codecs.push("vp8".into());
        }
        if kind == FormatKind::Audio {
            codecs.retain(|c| is_audio_codec(c));
        }
        let preference = self.language_preference.unwrap_or(-1);
        let format = Format {
            kind,
            width: size(self.width),
            height: size(self.height),
            fps: self.fps,
            bitrate: self.tbr.filter(|t| *t > 0.0).map(|t| (t * 1000.0) as u64),
            codecs,
            language: self.language.clone(),
            group: None,
            main: preference > 0,
            described: preference <= -10,
            protected: matches!(self.has_drm, Some(serde_json::Value::Bool(true))),
            source,
        };
        Some((format, file))
    }
}

/// The last error of yt-dlp, without addresses, which may carry tokens.
pub(crate) fn reason(stderr: &str) -> String {
    let line = stderr
        .lines()
        .rfind(|l| l.starts_with("ERROR:"))
        .or_else(|| stderr.lines().rfind(|l| !l.trim().is_empty()))
        .unwrap_or("unknown error");
    let words = line.trim_start_matches("ERROR:").split_whitespace();
    let safe: Vec<&str> = words
        .map(|w| if w.contains("://") { "<address>" } else { w })
        .collect();
    let text = safe.join(" ");
    text.chars().filter(|c| !c.is_control()).take(300).collect()
}

pub(crate) async fn collect(source: Option<impl AsyncRead + Unpin>) -> Vec<u8> {
    let mut data = Vec::new();
    if let Some(mut source) = source {
        let _ = (&mut source).take(MAX_ANSWER).read_to_end(&mut data).await;
        // Keeps the program from blocking on a full pipe.
        let _ = tokio::io::copy(&mut source, &mut tokio::io::sink()).await;
    }
    data
}

impl<F: Fn(Event)> Job<'_, F> {
    /// Asks about the page at the link. With `known_only`, yt-dlp does not
    /// guess about sites that it has no specific support for.
    ///
    /// `Ok(None)` if yt-dlp has nothing for this link or is turned off.
    pub async fn extract(&self, known_only: bool) -> Result<Option<Extracted>, Failure> {
        let Some(program) = self.extractor_program().await? else {
            return Ok(None);
        };
        let mut args: Vec<OsString> = [
            "--ignore-config",
            "--no-plugin-dirs",
            "--no-playlist",
            "--no-warnings",
            "--dump-single-json",
        ]
        .map(OsString::from)
        .into();
        if known_only {
            args.extend(["--use-extractors", "default,-generic"].map(OsString::from));
        }
        args.extend(self.session_arguments());
        args.extend(self.runtime_arguments().await?);
        // Nothing after this is read as an option.
        args.extend(["--", self.link.url.as_str()].map(OsString::from));
        match self.run_extractor(&program, args.clone()).await {
            Err(failure @ Failure::Fatal(Error::Extraction(_))) => {
                // The site may have changed since this yt-dlp was released.
                match self.update_ytdlp(&program).await? {
                    Some(newer) => self.run_extractor(&newer, args).await,
                    None => Err(failure),
                }
            }
            result => result,
        }
    }

    /// `None` if yt-dlp is turned off.
    pub async fn extractor_program(&self) -> Result<Option<PathBuf>, Failure> {
        Ok(match &self.options.site_extractor {
            SiteExtractor::Off => None,
            SiteExtractor::Program(path) => Some(path.clone()),
            SiteExtractor::Auto => Some(match in_path("yt-dlp") {
                Some(path) => path,
                None => self.own_ytdlp().await?,
            }),
            SiteExtractor::Managed(_) => Some(self.own_ytdlp().await?),
        })
    }

    pub fn session_arguments(&self) -> Vec<OsString> {
        let browser = self.options.cookies_from_browser.iter();
        browser
            .flat_map(|b| ["--cookies-from-browser".into(), b.into()])
            .collect()
    }

    /// YouTube needs to run its scripts.
    pub async fn runtime_arguments(&self) -> Result<Vec<OsString>, Failure> {
        let given = matches!(
            self.options.site_extractor,
            SiteExtractor::Program(_) | SiteExtractor::Off
        );
        if given || !needs_scripts(&self.link.url) {
            return Ok(Vec::new());
        }
        let mut runtime = OsString::from("deno:");
        runtime.push(self.deno().await?);
        Ok(vec!["--js-runtimes".into(), runtime])
    }

    async fn run_extractor(
        &self,
        program: &Path,
        args: Vec<OsString>,
    ) -> Result<Option<Extracted>, Failure> {
        (self.on_event)(Event::Extracting);
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(Error::io(program))?;
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let run = async { tokio::join!(collect(stdout), collect(stderr), child.wait()) };
        let (stdout, stderr, status) = tokio::select! {
            () = self.cancel.cancelled() => return Err(Error::Cancelled.into()),
            result = tokio::time::timeout(TIME_LIMIT, run) => {
                result.map_err(|_| Error::Extraction("it took too long".into()))?
            }
        };
        if status.map_err(Error::io(program))?.success() {
            return Ok(Some(read(&stdout)?));
        }
        let stderr = String::from_utf8_lossy(&stderr);
        // The first one is for sites left to the generic extractor.
        if stderr.contains("No suitable extractor") || stderr.contains("Unsupported URL") {
            return Ok(None);
        }
        if stderr.contains("DRM protected") {
            return Err(Error::Drm.into());
        }
        Err(Error::Extraction(reason(&stderr)).into())
    }
}

fn needs_scripts(url: &Url) -> bool {
    url.domain().is_some_and(|domain| {
        ["youtube.com", "youtu.be", "youtube-nocookie.com"]
            .iter()
            .any(|site| domain == *site || domain.ends_with(&format!(".{site}")))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_carry_no_addresses() {
        let text = "WARNING: x\nERROR: [a] 1: cannot read https://x.io/v?token=secret now\n";
        assert_eq!(reason(text), "[a] 1: cannot read <address> now");
    }

    #[test]
    fn splits_cookies() {
        let text = "a=1; Domain=.x.io; Path=/; Secure; b=2; Domain=.x.io";
        assert_eq!(
            cookies(text),
            ["a=1; Domain=.x.io; Path=/; Secure", "b=2; Domain=.x.io"]
        );
    }

    #[test]
    fn only_web_addresses_are_followed() {
        let answer = br#"{"formats":[{"url":"file:///etc/passwd"}]}"#;
        assert!(matches!(read(answer), Err(Error::Unsupported(_))));
    }

    #[test]
    fn files_win_over_their_playlists() {
        let answer = br#"{"formats":[
            {"format_id":"1","url":"https://x.io/a","width":256,"height":144,"tbr":60},
            {"format_id":"1-drc","url":"https://x.io/b","width":256,"height":144},
            {"format_id":"2","url":"https://x.io/c.m3u8","protocol":"m3u8_native","width":256,"height":144,"tbr":170},
            {"format_id":"3","url":"https://x.io/d.m3u8","protocol":"m3u8_native","width":1280,"height":720}]}"#;
        let found = read(answer).unwrap();
        let heights: Vec<_> = found.formats.iter().map(Format::quality).collect();
        assert_eq!(heights, [Some(144), Some(720)]);
        assert_eq!(found.files.len(), 2);
    }

    #[test]
    fn reads_separate_picture_and_sound() {
        let answer = br#"{"id":"1","title":"T","formats":[
            {"format_id":"sb","url":"https://x.io/s","protocol":"mhtml","vcodec":"none","acodec":"none"},
            {"format_id":"v","url":"https://x.io/v","vcodec":"avc1","acodec":"none","width":1920,"height":1080},
            {"format_id":"a","url":"https://x.io/a","vcodec":"none","acodec":"mp4a.40.2","tbr":128}]}"#;
        let found = read(answer).unwrap();
        let kinds: Vec<FormatKind> = found.formats.iter().map(|f| f.kind).collect();
        assert_eq!(kinds, [FormatKind::Video, FormatKind::Audio]);
        assert_eq!(found.formats[0].quality(), Some(1080));
    }
}
