//! Identifies content by its first bytes, falling back to `Content-Type`.

/// Bytes of the file needed for reliable detection.
pub(crate) const SNIFF_LEN: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A media file, with the extension to use when the name has none.
    Media(&'static str),
    Hls,
    Dash,
    Html,
    Unknown,
}

pub(crate) fn sniff(head: &[u8], content_type: Option<&str>) -> Kind {
    by_bytes(head)
        .or_else(|| content_type.and_then(by_type))
        .unwrap_or(Kind::Unknown)
}

fn by_bytes(b: &[u8]) -> Option<Kind> {
    let at = |pos: usize, magic: &[u8]| b.get(pos..pos + magic.len()) == Some(magic);
    if at(4, b"ftyp") {
        return Some(Kind::Media(match b.get(8..12) {
            Some(b"qt  ") => "mov",
            Some(b"M4A ") => "m4a",
            Some(brand) if brand.starts_with(b"3g") => "3gp",
            // Image brands share the container but are not video.
            Some(b"avif" | b"heic" | b"heix" | b"mif1") => return Some(Kind::Unknown),
            _ => "mp4",
        }));
    }
    // Old QuickTime files start directly with one of these boxes.
    if at(4, b"moov") || at(4, b"mdat") || at(4, b"wide") {
        return Some(Kind::Media("mov"));
    }
    if at(0, &[0x1A, 0x45, 0xDF, 0xA3]) {
        let webm = b[..b.len().min(64)].windows(4).any(|w| w == b"webm");
        return Some(Kind::Media(if webm { "webm" } else { "mkv" }));
    }
    if at(0, b"RIFF") && at(8, b"AVI ") {
        return Some(Kind::Media("avi"));
    }
    if at(0, b"FLV\x01") {
        return Some(Kind::Media("flv"));
    }
    if at(0, &[0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11]) {
        return Some(Kind::Media("wmv"));
    }
    if at(0, b"OggS") {
        return Some(Kind::Media("ogv"));
    }
    if at(0, &[0, 0, 1, 0xBA]) {
        return Some(Kind::Media("mpg"));
    }
    if at(0, &[0x47]) && at(188, &[0x47]) && at(376, &[0x47]) {
        return Some(Kind::Media("ts"));
    }

    let text = String::from_utf8_lossy(&b[..b.len().min(1024)]);
    let text = text.trim_start_matches('\u{feff}').trim_start();
    if text.starts_with("#EXTM3U") {
        return Some(Kind::Hls);
    }
    let lower = text.to_ascii_lowercase();
    if lower.starts_with("<!doctype html") || lower.starts_with("<html") {
        return Some(Kind::Html);
    }
    if text.starts_with('<') && text.contains("<MPD") {
        return Some(Kind::Dash);
    }
    None
}

fn by_type(content_type: &str) -> Option<Kind> {
    let mime = content_type.split(';').next()?.trim().to_ascii_lowercase();
    Some(match mime.as_str() {
        "application/vnd.apple.mpegurl" | "application/x-mpegurl" | "audio/mpegurl" => Kind::Hls,
        "application/dash+xml" => Kind::Dash,
        "text/html" | "application/xhtml+xml" => Kind::Html,
        "video/webm" => Kind::Media("webm"),
        "video/quicktime" => Kind::Media("mov"),
        "video/x-matroska" => Kind::Media("mkv"),
        "video/mp2t" => Kind::Media("ts"),
        "video/mpeg" => Kind::Media("mpg"),
        "video/ogg" => Kind::Media("ogv"),
        _ if mime.starts_with("video/") => Kind::Media("mp4"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_win_over_content_type() {
        let mp4 = b"\0\0\0\x20ftypisom\0\0\0\0";
        assert_eq!(sniff(mp4, Some("text/html")), Kind::Media("mp4"));
        assert_eq!(sniff(b"<!DOCTYPE html>", Some("video/mp4")), Kind::Html);
    }

    #[test]
    fn detects_containers_and_manifests() {
        assert_eq!(sniff(b"\0\0\0\x14ftypqt  ", None), Kind::Media("mov"));
        assert_eq!(sniff(b"\0\0\0\x14ftypavif", None), Kind::Unknown);
        let webm = b"\x1A\x45\xDF\xA3\x9F\x42\x82\x84webm";
        assert_eq!(sniff(webm, None), Kind::Media("webm"));
        assert_eq!(
            sniff(b"\x1A\x45\xDF\xA3\x42\x82matroska", None),
            Kind::Media("mkv")
        );
        assert_eq!(sniff(b"\xEF\xBB\xBF#EXTM3U\n", None), Kind::Hls);
        assert_eq!(sniff(b"<?xml version='1.0'?><MPD>", None), Kind::Dash);
    }

    #[test]
    fn falls_back_to_content_type() {
        assert_eq!(sniff(b"????", Some("video/mp4")), Kind::Media("mp4"));
        assert_eq!(sniff(b"", Some("Text/HTML; charset=x")), Kind::Html);
        assert_eq!(sniff(b"PK\x03\x04", Some("application/zip")), Kind::Unknown);
    }
}
