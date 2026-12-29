//! Chooses a safe local file name from what the server says.

use percent_encoding::percent_decode_str;
use reqwest::Url;

/// Leaves room for our suffixes under the usual 255-byte limit.
const MAX_BYTES: usize = 200;

const EXTENSIONS: &[&str] = &[
    "mp4", "m4v", "m4a", "mov", "webm", "mkv", "avi", "flv", "wmv", "asf", "ogv", "ogg", "mpg",
    "mpeg", "ts", "m2ts", "mts", "3gp", "3g2", "vob",
];

pub(crate) fn file_name(disposition: Option<&str>, url: &Url, extension: &str) -> String {
    let raw = disposition
        .and_then(from_disposition)
        .or_else(|| from_url(url))
        .unwrap_or_default();
    let mut name = sanitize(&raw);
    if name.is_empty() {
        name = "video".into();
    }
    let known = name
        .rsplit_once('.')
        .is_some_and(|(_, e)| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()));
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if known && !stem.is_empty() => (stem, ext),
        _ => (name.as_str(), extension),
    };
    let mut end = stem.len().min(MAX_BYTES);
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}.{ext}", &stem[..end])
}

fn from_url(url: &Url) -> Option<String> {
    let last = url.path_segments()?.rfind(|s| !s.is_empty())?;
    Some(percent_decode_str(last).decode_utf8_lossy().into_owned())
}

fn from_disposition(header: &str) -> Option<String> {
    let mut plain = None;
    for part in split_params(header) {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            // RFC 5987: charset'language'percent-encoded. It takes precedence.
            "filename*" => {
                let encoded = value.splitn(3, '\'').nth(2)?;
                return Some(percent_decode_str(encoded).decode_utf8_lossy().into_owned());
            }
            "filename" => plain = Some(value.trim_matches('"').replace("\\\"", "\"")),
            _ => {}
        }
    }
    plain
}

/// Splits on `;` outside quotes.
fn split_params(header: &str) -> impl Iterator<Item = &str> {
    let mut quoted = false;
    header.split(move |c| {
        if c == '"' {
            quoted = !quoted;
        }
        c == ';' && !quoted
    })
}

/// Removes everything that could escape the directory or upset a terminal.
fn sanitize(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .map(|c| match c {
            '/' | '\\' => '_',
            c => c,
        })
        .filter(|c| !c.is_control() && !is_bidi(*c))
        .collect();
    clean
        .trim()
        .trim_start_matches(['.', '-'])
        .trim()
        .to_owned()
}

/// Direction overrides can disguise an extension.
fn is_bidi(c: char) -> bool {
    matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(disposition: Option<&str>, url: &str) -> String {
        file_name(disposition, &Url::parse(url).unwrap(), "mp4")
    }

    #[test]
    fn uses_url_and_fixes_extension() {
        assert_eq!(
            name(None, "https://x.io/a/My%20clip.webm?t=1"),
            "My clip.webm"
        );
        assert_eq!(name(None, "https://x.io/watch.php"), "watch.php.mp4");
        assert_eq!(name(None, "https://x.io/"), "video.mp4");
    }

    #[test]
    fn prefers_disposition() {
        let u = "https://x.io/dl";
        assert_eq!(name(Some("attachment; filename=\"a;b.mp4\""), u), "a;b.mp4");
        let both = "attachment; filename=\"x.mp4\"; filename*=UTF-8''ni%C3%B1o.mp4";
        assert_eq!(name(Some(both), u), "niño.mp4");
    }

    #[test]
    fn cannot_escape_directory() {
        let u = "https://x.io/dl";
        assert_eq!(
            name(Some("attachment; filename=\"../../.bashrc\""), u),
            "_.._.bashrc.mp4"
        );
        assert_eq!(
            name(None, "https://x.io/..%2F..%2Fetc%2Fpasswd"),
            "_.._etc_passwd.mp4"
        );
        assert_eq!(
            name(Some("inline; filename=\"-rf\u{1b}[2J.mp4\""), u),
            "rf[2J.mp4"
        );
        assert_eq!(name(Some("inline; filename=\"..\""), u), "video.mp4");
    }

    #[test]
    fn truncates_on_char_boundary() {
        let long = format!("https://x.io/{}.mp4", "%C3%B1".repeat(300));
        let n = name(None, &long);
        assert!(n.len() <= MAX_BYTES + 4 && n.ends_with("ñ.mp4"));
    }
}
