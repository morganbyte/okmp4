//! Recognizes links to the same video in different qualities.
//!
//! Sites that publish each quality on its own tend to put it in the address, as
//! in `1080P_8000K_12345.mp4` or `/clip/720p/index.m3u8`.

use percent_encoding::percent_decode_str;
use reqwest::Url;

use crate::name::{is_generic, is_video_extension};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Version {
    /// Equal for all the versions of a video.
    pub key: String,
    /// What the key would be if other links showed that this one, which does
    /// not tell its quality, is the original of some versions.
    pub original_of: Option<String>,
    /// Short side of the picture, if the address tells it.
    pub quality: Option<u32>,
    pub kbps: Option<u32>,
}

/// Technical words, which also change between versions.
const CODECS: &[&str] = &[
    "h264", "h265", "x264", "x265", "avc", "hevc", "vp8", "vp9", "av1", "aac", "opus", "mpeg4",
    "fmp4", "urlset",
];

/// Shorter names, such as "1" or "hd", do not identify a video by themselves.
const MIN_KEY: usize = 4;

pub(crate) fn version(url: &Url) -> Version {
    let mut qualities = Vec::new();
    let mut kbps = None;
    let mut original_of = None;
    let segments: Vec<_> = url.path_segments().into_iter().flatten().collect();
    for segment in segments.iter().rev().filter(|s| !s.is_empty()) {
        let text = percent_decode_str(segment)
            .decode_utf8_lossy()
            .to_lowercase();
        let mut rest: Vec<&str> = Vec::new();
        for token in text.split(|c: char| !c.is_alphanumeric()) {
            if let Some(q) = quality(token) {
                qualities.push(q);
            } else if let Some(k) = bitrate(token) {
                kbps = kbps.or(Some(k));
            } else if !token.is_empty()
                && !CODECS.contains(&token)
                && !is_video_extension(token)
                && !rest.contains(&token)
            {
                rest.push(token);
            }
        }
        let key = rest.join("_");
        if key.len() < MIN_KEY || is_generic(&key) {
            continue;
        }
        if qualities.is_empty() {
            original_of = Some(key);
            break;
        }
        qualities.sort_unstable();
        qualities.dedup();
        // Several at once mean that the link adapts to the viewer.
        let (quality, kbps) = match qualities[..] {
            [only] => (Some(only), kbps),
            _ => (None, None),
        };
        return Version {
            key,
            original_of,
            quality,
            kbps,
        };
    }
    // Nothing says that this is a version of anything else.
    Version {
        key: url.to_string(),
        original_of,
        quality: None,
        kbps: None,
    }
}

/// `1080p`, `1080p60` or `1920x1080`.
fn quality(token: &str) -> Option<u32> {
    let plausible = |n: &u32| (100..=4320).contains(n);
    if let Some((width, height)) = token.split_once('x') {
        let (width, height): (u32, u32) = (width.parse().ok()?, height.parse().ok()?);
        return Some(width.min(height)).filter(plausible);
    }
    let (height, fps) = token.split_once('p')?;
    if !fps.is_empty() && !fps.parse().is_ok_and(|f: u32| (10..=240).contains(&f)) {
        return None;
    }
    height.parse().ok().filter(plausible)
}

/// `8000k`.
fn bitrate(token: &str) -> Option<u32> {
    let number = token.strip_suffix('k')?;
    number.parse().ok().filter(|n| (100..100_000).contains(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &str) -> (String, Option<u32>, Option<u32>) {
        let v = version(&Url::parse(&format!("https://x.io{path}")).unwrap());
        (v.key, v.quality, v.kbps)
    }

    #[test]
    fn groups_qualities_of_a_video() {
        let id = || "422794901".to_owned();
        let stream = "/hls/1080P_8000K_422794901.mp4/master.m3u8?h=1";
        assert_eq!(read(stream), (id(), Some(1080), Some(8000)));
        let file = "/422794901/240P_1000K_422794901.mp4";
        assert_eq!(read(file), (id(), Some(240), Some(1000)));
        let all = "/hls/,1080P_8000K,720P_4000K,_422794901.mp4.urlset/master.m3u8";
        assert_eq!(read(all), (id(), None, None));
    }

    #[test]
    fn looks_at_folders_when_the_name_says_little() {
        let clip = || "my_clip".to_owned();
        assert_eq!(read("/my-clip/720p/index.m3u8"), (clip(), Some(720), None));
        assert_eq!(read("/my-clip/360p.mp4"), (clip(), Some(360), None));
        assert_eq!(read("/a/my_clip_1920x1080.mp4"), (clip(), Some(1080), None));
        assert_eq!(read("/a/my_clip_720p30.mp4"), (clip(), Some(720), None));
    }

    #[test]
    fn relates_the_original_to_its_versions() {
        let read = |path: &str| version(&Url::parse(&format!("https://x.io{path}")).unwrap());
        let original = read("/c/c0/My_Clip_4K.webm");
        let small = read("/transcoded/c/c0/My_Clip_4K.webm/My_Clip_4K.webm.360p.vp9.webm");
        assert_eq!(small.quality, Some(360));
        assert_eq!(original.original_of, Some(small.key));
    }

    #[test]
    fn unrelated_links_stay_apart() {
        assert_ne!(read("/a/video.mp4").0, read("/b/video.mp4").0);
        assert_ne!(read("/a/clip.mp4").0, read("/a/clip.webm").0);
        assert_eq!(read("/a/mp4p.mp4").1, None);
    }
}
