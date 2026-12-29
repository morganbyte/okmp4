//! Finds the videos of a web page by reading its HTML. Scripts do not run.

use std::collections::HashSet;

use percent_encoding::percent_decode_str;
use reqwest::Url;
use scraper::{ElementRef, Html, Selector};
use serde_json::Value;

/// Something in the page that looks like a video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub url: Url,
    /// Candidates of the same group are versions of the same video.
    pub group: usize,
    /// Title given by the page to this video in particular.
    pub title: Option<String>,
}

#[derive(Debug, Default)]
pub(crate) struct Page {
    pub title: Option<String>,
    /// The most reliable first.
    pub candidates: Vec<Candidate>,
    /// Other pages shown inside this one, usually players.
    pub frames: Vec<Url>,
}

/// More than this is a catalog or noise, not a page with a video.
const MAX_CANDIDATES: usize = 40;
const MAX_FRAMES: usize = 6;
const EXTENSIONS: &[&str] = &[".m3u8", ".mpd", ".mp4", ".m4v", ".webm", ".mov", ".mkv"];

struct Collector {
    base: Url,
    seen: HashSet<Url>,
    candidates: Vec<Candidate>,
    group: usize,
}

impl Collector {
    fn add(&mut self, link: &str, title: Option<&str>) {
        let Some(url) = join(&self.base, link) else {
            return;
        };
        if self.candidates.len() < MAX_CANDIDATES && self.seen.insert(url.clone()) {
            self.candidates.push(Candidate {
                url,
                group: self.group,
                title: title.map(str::to_owned).filter(|t| !t.is_empty()),
            });
        }
    }
}

fn join(base: &Url, link: &str) -> Option<Url> {
    let link = link.trim();
    if link.is_empty() || link.starts_with('#') {
        return None;
    }
    let mut url = base.join(link).ok()?;
    url.set_fragment(None);
    // Discards "blob:", "data:" and "javascript:".
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn select<'a>(html: &'a Html, selector: &str) -> impl Iterator<Item = ElementRef<'a>> {
    let selector = Selector::parse(selector).expect("the selector is valid");
    html.select(&selector).collect::<Vec<_>>().into_iter()
}

pub(crate) fn read(text: &str, url: &Url) -> Page {
    let html = Html::parse_document(text);
    let base = select(&html, "base[href]")
        .next()
        .and_then(|b| join(url, b.attr("href")?))
        .unwrap_or_else(|| url.clone());
    let mut found = Collector {
        base: base.clone(),
        seen: HashSet::from([url.clone()]),
        candidates: Vec::new(),
        group: 0,
    };

    for script in select(&html, r#"script[type="application/ld+json"]"#) {
        let text: String = script.text().collect();
        if let Ok(value) = serde_json::from_str(&text) {
            linked_data(&value, &mut found, 0);
        }
    }
    let sources = Selector::parse("source").expect("the selector is valid");
    for video in select(&html, "video") {
        found.group += 1;
        let title = video.attr("title").or(video.attr("aria-label"));
        for element in std::iter::once(video).chain(video.select(&sources)) {
            for name in ["src", "data-src"] {
                if let Some(link) = element.attr(name) {
                    found.add(link, title);
                }
            }
        }
    }
    found.group += 1;
    for name in [
        "og:video:secure_url",
        "og:video:url",
        "og:video",
        "twitter:player:stream",
    ] {
        for link in meta(&html, name) {
            // Many sites put the address of their player here.
            if has_video_extension(&link) {
                found.add(&link, None);
            }
        }
    }
    // Players receive the address from a script, or from an attribute of
    // their own. Manifests go first: they offer every quality.
    let links = scan(text);
    let (manifests, files): (Vec<_>, Vec<_>) = links
        .into_iter()
        .partition(|l| l.contains(".m3u8") || l.contains(".mpd"));
    for link in manifests.iter().chain(&files) {
        found.group += 1;
        found.add(link, None);
    }

    let mut frames = Vec::new();
    for frame in select(&html, "iframe") {
        let link = ["src", "data-src", "data-lazy-src"]
            .iter()
            .find_map(|a| join(&base, frame.attr(a)?));
        if let Some(link) = link.filter(|l| !frames.contains(l) && l != url) {
            frames.push(link);
        }
    }
    frames.truncate(MAX_FRAMES);

    let title = meta(&html, "og:title").next().or_else(|| {
        let title = select(&html, "head title").next()?;
        Some(title.text().collect())
    });
    Page {
        title: title.map(|t| spaces(&t)).filter(|t| !t.is_empty()),
        candidates: found.candidates,
        frames,
    }
}

/// Collapses line breaks and repeated spaces.
fn spaces(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn meta<'a>(html: &'a Html, name: &'a str) -> impl Iterator<Item = String> + 'a {
    select(html, "meta[content]")
        .filter(move |m| m.attr("property").or(m.attr("name")) == Some(name))
        .filter_map(|m| Some(m.attr("content")?.to_owned()))
}

/// Looks for schema.org videos at any depth.
fn linked_data(value: &Value, found: &mut Collector, depth: usize) {
    if depth > 16 {
        return;
    }
    match value {
        Value::Array(list) => list.iter().for_each(|v| linked_data(v, found, depth + 1)),
        Value::Object(map) => {
            let is_video = match map.get("@type") {
                Some(Value::String(t)) => t == "VideoObject",
                Some(Value::Array(types)) => types.iter().any(|t| t == "VideoObject"),
                _ => false,
            };
            if is_video && let Some(link) = map.get("contentUrl").and_then(Value::as_str) {
                found.group += 1;
                let title = map.get("name").and_then(Value::as_str).map(spaces);
                found.add(link, title.as_deref());
            }
            map.values().for_each(|v| linked_data(v, found, depth + 1));
        }
        _ => {}
    }
}

fn has_video_extension(link: &str) -> bool {
    let path = link.split(['?', '#']).next().unwrap_or(link);
    let path = path.to_ascii_lowercase();
    EXTENSIONS.iter().any(|e| path.ends_with(e))
}

/// Finds links to videos anywhere in the text, including inside scripts.
fn scan(text: &str) -> Vec<String> {
    let text = text
        .replace("\\/", "/")
        .replace("\\u002F", "/")
        .replace("\\u002f", "/")
        .replace("\\u0026", "&")
        .replace("&amp;", "&")
        .replace("&quot;", "\"");
    // ASCII lowercase keeps every position in place.
    let lower = text.to_ascii_lowercase();
    let is_end = |c: char| c.is_whitespace() || "\"'`<>(){}[]|\\,;".contains(c);

    let mut hits: Vec<(usize, usize)> = EXTENSIONS
        .iter()
        .flat_map(|e| lower.match_indices(e).map(|(at, e)| (at, at + e.len())))
        .collect();
    hits.sort_unstable();

    let mut links: Vec<String> = Vec::new();
    for (at, after) in hits {
        // Rules out names such as "a.mp4.jpg" or "a.movie".
        let next = text[after..].chars().next();
        if next.is_some_and(|c| !is_end(c) && !"?#&%".contains(c)) {
            continue;
        }
        let before = &text[..at];
        let start = before.rfind(is_end).map_or(0, |i| {
            i + before[i..].chars().next().map_or(1, char::len_utf8)
        });
        let end = text[after..].find(is_end).map_or(text.len(), |i| after + i);
        let mut link = text[start..end].to_owned();
        // An address inside the query of another one, as in "?file=https...".
        let encoded = link.to_ascii_lowercase().rfind("http%3a%2f%2f");
        let encoded = encoded.or(link.to_ascii_lowercase().rfind("https%3a%2f%2f"));
        if let Some(i) = encoded {
            let inner = link[i..].split('&').next().unwrap_or_default();
            link = percent_decode_str(inner).decode_utf8_lossy().into_owned();
        } else if let Some(i) = link.rfind("http").filter(|i| *i > 0) {
            link.drain(..i);
        }
        if link.len() < 2048 && !links.contains(&link) {
            links.push(link);
        }
        if links.len() >= MAX_CANDIDATES {
            break;
        }
    }
    links
}

/// Sites whose players okmp4 cannot read by itself.
pub(crate) fn is_known_site(url: &Url) -> bool {
    const SITES: &[&str] = &[
        "youtube.com",
        "youtube-nocookie.com",
        "youtu.be",
        "vimeo.com",
        "dailymotion.com",
        "facebook.com",
        "instagram.com",
        "tiktok.com",
        "twitter.com",
        "x.com",
        "twitch.tv",
    ];
    let host = url.host_str().unwrap_or_default();
    SITES.iter().any(|s| {
        host.strip_suffix(s)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(html: &str) -> Page {
        read(html, &Url::parse("https://x.io/watch/1?a=b").unwrap())
    }

    fn links(page: &Page) -> Vec<(&str, usize)> {
        let candidates = page.candidates.iter();
        candidates.map(|c| (c.url.as_str(), c.group)).collect()
    }

    #[test]
    fn reads_video_elements() {
        let p = page(
            r#"<title>
              My   clip </title><base href="/media/">
            <video src="blob:https://x.io/1"><source src="a.mp4"><source src="a.webm"></video>
            <video data-src="//cdn.io/b.mp4" title="Second"></video>"#,
        );
        let expected = [
            ("https://x.io/media/a.mp4", 1),
            ("https://x.io/media/a.webm", 1),
            ("https://cdn.io/b.mp4", 2),
        ];
        assert_eq!(links(&p), expected);
        assert_eq!(p.title.as_deref(), Some("My clip"));
        assert_eq!(p.candidates[2].title.as_deref(), Some("Second"));
    }

    #[test]
    fn reads_metadata() {
        let p = page(
            r#"<meta property="og:title" content="Title &amp; more">
            <meta property="og:video" content="https://x.io/embed/1">
            <meta property="og:video" content="https://x.io/og.mp4?x=1&amp;y=2">
            <script type="application/ld+json">{"@graph":[{"@type":["VideoObject"],
              "name":"Named","contentUrl":"/ld.mp4"}]}</script>"#,
        );
        let found: Vec<_> = links(&p).iter().map(|l| l.0.to_owned()).collect();
        assert_eq!(
            found[..2],
            ["https://x.io/ld.mp4", "https://x.io/og.mp4?x=1&y=2"]
        );
        assert_eq!(p.candidates[0].title.as_deref(), Some("Named"));
        assert_eq!(p.title.as_deref(), Some("Title & more"));
    }

    #[test]
    fn scans_scripts() {
        let found = scan(
            r#"<script>setup({file:"https:\/\/c.io\/v\/a.mp4?t=1\u0026s=2",poster:'a.mp4.jpg',
            hls: '/live/master.m3u8', type: "video/mp4", film: "x.movie"})</script>
            <a href="/play?file=https%3A%2F%2Fc.io%2Fb.mp4&amp;z=1">niño</a> ñ.mp4"#,
        );
        let expected = [
            "https://c.io/v/a.mp4?t=1&s=2",
            "/live/master.m3u8",
            "https://c.io/b.mp4",
            "ñ.mp4",
        ];
        assert_eq!(found, expected);
    }

    #[test]
    fn manifests_go_before_files_found_in_scripts() {
        let p = page(r#"<script>a("https://x.io/1.mp4", "https://x.io/2.m3u8")</script>"#);
        assert_eq!(p.candidates[0].url.path(), "/2.m3u8");
    }

    #[test]
    fn lists_frames_and_recognizes_sites() {
        let p = page(
            r#"<iframe src="https://www.youtube.com/embed/1"></iframe><iframe src="about:blank">
            </iframe><iframe data-src="/player/1"></iframe>"#,
        );
        assert_eq!(p.frames.len(), 2);
        assert!(is_known_site(&p.frames[0]));
        assert!(!is_known_site(&p.frames[1]));
        assert!(!is_known_site(&Url::parse("https://notx.com/").unwrap()));
    }

    #[test]
    fn survives_nonsense() {
        assert!(page("").candidates.is_empty());
        assert!(
            page("<video src='http://['><base href='::'>.mp4")
                .candidates
                .len()
                <= 1
        );
        assert!(scan(&"a.mp4 ".repeat(100_000)).len() <= MAX_CANDIDATES);
    }
}
