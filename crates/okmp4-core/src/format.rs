//! The versions of a video that a stream offers, and how to choose among them.

use std::cmp::Reverse;

use reqwest::Url;

use crate::Error;

/// What to look for in a stream.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Preferences {
    /// Highest resolution allowed, as the short side of the picture: 1080 means
    /// 1080p, also for vertical videos.
    pub max: Option<u32>,
    /// Prefer H.264 and AAC, which play anywhere, over higher quality.
    pub compat: bool,
    /// Leave out the picture.
    pub audio_only: bool,
}

/// What a format contains.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FormatKind {
    /// Only picture.
    Video,
    /// Only sound.
    Audio,
    /// Picture and sound together, or not specified by the stream.
    Complete,
}

#[derive(Debug, Clone)]
pub(crate) struct Format {
    pub kind: FormatKind,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub bitrate: Option<u64>,
    pub codecs: Vec<String>,
    pub language: Option<String>,
    /// For audio, the group it belongs to. For video, the group it needs.
    pub group: Option<String>,
    /// The stream marks this audio as the main one.
    pub main: bool,
    /// Narration of the images for blind people.
    pub described: bool,
    pub protected: bool,
    pub source: Source,
}

#[derive(Debug, Clone)]
pub(crate) enum Source {
    /// An HLS playlist that still has to be read.
    Playlist(Url),
    Track(Track),
}

/// The pieces that, joined in order, make a media file.
#[derive(Debug, Clone, Default)]
pub(crate) struct Track {
    pub segments: Vec<Segment>,
    /// Timestamps may jump between segments.
    pub discontinuous: bool,
    /// Recognizes the content when its addresses change on every visit.
    pub identity: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct Segment {
    pub url: Url,
    /// Half-open byte range within the resource.
    pub range: Option<(u64, u64)>,
    /// Zero for initialization data.
    pub seconds: f64,
    pub key: Option<SegmentKey>,
    /// Its existence was deduced from durations, which may be rounded.
    pub optional: bool,
}

/// Standard HLS encryption, whose key the server hands out to anyone who can
/// read the stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SegmentKey {
    pub url: Url,
    pub iv: [u8; 16],
}

impl Format {
    /// Resolution as people name it: the short side.
    pub fn quality(&self) -> Option<u32> {
        Some(self.width?.min(self.height?))
    }

    fn has_codec(&self, prefixes: &[&str]) -> bool {
        self.codecs
            .iter()
            .any(|c| prefixes.iter().any(|p| c.starts_with(p)))
    }

    /// HLS lists the codecs of the audio group together with those of the video.
    fn has_only_aac(&self) -> bool {
        let mut audio = self.codecs.iter().filter(|c| is_audio_codec(c));
        audio.all(|c| c.starts_with("mp4a"))
    }
}

/// Codecs that belong in an MP4 file. Others go to MKV, which takes anything.
const MP4_CODECS: &[&str] = &[
    "avc", "hvc", "hev", "av01", "dvh", "dva", "mp4a", "mp4v", "ac-3", "ec-3",
];
const AUDIO_CODECS: &[&str] = &[
    "mp4a", "ac-3", "ec-3", "opus", "vorbis", "flac", "fLaC", "mp3",
];

pub(crate) fn is_audio_codec(codec: &str) -> bool {
    AUDIO_CODECS.iter().any(|p| codec.starts_with(p))
}

pub(crate) fn fits_mp4(formats: &[&Format]) -> bool {
    formats
        .iter()
        .flat_map(|f| &f.codecs)
        .all(|c| MP4_CODECS.iter().any(|p| c.starts_with(p)))
}

/// Picks the best format, plus the audio to add if it has none. Returns their
/// positions.
pub(crate) fn select(formats: &[Format], prefs: Preferences) -> Result<Vec<usize>, Error> {
    if formats.is_empty() {
        return Err(Error::Unsupported("the stream contains no video or audio"));
    }
    let usable: Vec<usize> = (0..formats.len())
        .filter(|&i| !formats[i].protected)
        .collect();
    let has_video = formats.iter().any(|f| f.kind != FormatKind::Audio);
    let videos: Vec<usize> = usable
        .iter()
        .copied()
        .filter(|&i| formats[i].kind != FormatKind::Audio)
        .collect();
    if prefs.audio_only && !usable.is_empty() {
        let audios: Vec<usize> = usable
            .iter()
            .copied()
            .filter(|&i| formats[i].kind == FormatKind::Audio)
            .collect();
        // Without separate audio, it has to come out of a complete format.
        let complete = || {
            let is_complete = |i: &usize| formats[*i].kind == FormatKind::Complete;
            let among: Vec<usize> = usable.iter().copied().filter(is_complete).collect();
            best_video(formats, &among, prefs)
        };
        return match best_audio(formats, &audios, prefs).or_else(complete) {
            Some(i) => Ok(vec![i]),
            None if formats.iter().any(|f| f.protected) => Err(Error::Drm),
            None => Err(Error::Unsupported("the stream has no audio")),
        };
    }
    if usable.is_empty() || (has_video && videos.is_empty()) {
        return Err(Error::Drm);
    }

    let Some(video) = best_video(formats, &videos, prefs) else {
        return Ok(vec![
            best_audio(formats, &usable, prefs).expect("not empty"),
        ]);
    };
    if formats[video].kind == FormatKind::Complete {
        return Ok(vec![video]);
    }
    let related = |i: &usize| {
        formats[*i].kind == FormatKind::Audio && formats[*i].group == formats[video].group
    };
    let audios: Vec<usize> = usable.iter().copied().filter(related).collect();
    match best_audio(formats, &audios, prefs) {
        Some(audio) => Ok(vec![video, audio]),
        // A silent result would look like a bug, so say why instead.
        None if (0..formats.len()).any(|i| related(&i)) => Err(Error::Drm),
        None => Ok(vec![video]),
    }
}

fn best_video(formats: &[Format], among: &[usize], prefs: Preferences) -> Option<usize> {
    let fits = |i: &&usize| {
        prefs
            .max
            .is_none_or(|max| formats[**i].quality().is_none_or(|q| q <= max))
    };
    let score = |i: &&usize| {
        let f = &formats[**i];
        (
            prefs.compat && f.has_codec(&["avc"]),
            prefs.compat && f.has_only_aac(),
            // Most players show the wrong colors for pure Dolby Vision.
            !f.has_codec(&["dvh", "dva"]),
            f.quality(),
            f.width.unwrap_or(0) as u64 * f.height.unwrap_or(0) as u64,
            f.fps.map(|fps| (fps * 1000.0) as u64),
            f.bitrate,
            Reverse(**i),
        )
    };
    let allowed = among.iter().filter(fits).max_by_key(score);
    // Nothing is small enough: the smallest is the closest to the request.
    let smallest = || among.iter().min_by_key(|i| (formats[**i].quality(), **i));
    allowed.or_else(smallest).copied()
}

fn best_audio(formats: &[Format], among: &[usize], prefs: Preferences) -> Option<usize> {
    // The main language is the one marked as such or, if none is, the first.
    let main = among
        .iter()
        .max_by_key(|i| (!formats[**i].described, formats[**i].main, Reverse(**i)))?;
    let language = &formats[*main].language;
    among
        .iter()
        .max_by_key(|i| {
            let f = &formats[**i];
            (
                !f.described,
                f.language == *language,
                prefs.compat && f.has_codec(&["mp4a"]),
                f.main,
                f.bitrate,
                Reverse(**i),
            )
        })
        .copied()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn format(kind: FormatKind, size: (u32, u32), kbps: u64, codec: &str) -> Format {
        Format {
            kind,
            width: Some(size.0).filter(|w| *w > 0),
            height: Some(size.1).filter(|h| *h > 0),
            fps: None,
            bitrate: Some(kbps * 1000),
            codecs: vec![codec.into()],
            language: None,
            group: None,
            main: false,
            described: false,
            protected: false,
            source: Source::Track(Track::default()),
        }
    }

    use FormatKind::{Audio, Complete, Video};

    fn pick(formats: &[Format], max: Option<u32>, compat: bool) -> Vec<usize> {
        let prefs = Preferences {
            max,
            compat,
            audio_only: false,
        };
        select(formats, prefs).unwrap()
    }

    #[test]
    fn best_quality_by_default() {
        let f = [
            format(Video, (1280, 720), 9000, "avc1"),
            format(Video, (3840, 2160), 5000, "vp09"),
            format(Video, (3840, 2160), 7000, "av01"),
            format(Audio, (0, 0), 128, "mp4a"),
            format(Audio, (0, 0), 160, "opus"),
        ];
        assert_eq!(pick(&f, None, false), [2, 4]);
        assert_eq!(pick(&f, None, true), [0, 3]);
        assert_eq!(pick(&f, Some(1080), false), [0, 4]);
        // Nothing is that small.
        assert_eq!(pick(&f, Some(144), false), [0, 4]);
    }

    #[test]
    fn compat_considers_the_audio_of_the_group() {
        let mut f = [
            format(Complete, (1920, 1080), 9000, "avc1"),
            format(Complete, (1920, 1080), 8000, "avc1"),
        ];
        f[0].codecs.push("ac-3".into());
        f[1].codecs.push("mp4a.40.2".into());
        assert_eq!(pick(&f, None, false), [0]);
        assert_eq!(pick(&f, None, true), [1]);
    }

    #[test]
    fn audio_only() {
        let prefs = Preferences {
            audio_only: true,
            ..Preferences::default()
        };
        let f = [
            format(Complete, (1920, 1080), 9000, "avc1"),
            format(Audio, (0, 0), 128, "mp4a"),
        ];
        assert_eq!(select(&f, prefs).unwrap(), [1]);
        assert_eq!(select(&f[..1], prefs).unwrap(), [0]);
        let silent = [format(Video, (1920, 1080), 9000, "avc1")];
        assert!(matches!(select(&silent, prefs), Err(Error::Unsupported(_))));
    }

    #[test]
    fn vertical_videos_use_the_short_side() {
        let f = [
            format(Complete, (1080, 1920), 5000, "avc1"),
            format(Complete, (720, 1280), 3000, "avc1"),
        ];
        assert_eq!(pick(&f, Some(1080), false), [0]);
        assert_eq!(pick(&f, Some(720), false), [1]);
    }

    #[test]
    fn audio_respects_group_language_and_purpose() {
        let mut f = vec![format(Video, (1920, 1080), 5000, "avc1")];
        f[0].group = Some("hi".into());
        for (group, language, main, described) in [
            ("lo", "en", true, false),
            ("hi", "de", false, false),
            ("hi", "en", true, false),
            ("hi", "en", false, true),
        ] {
            let mut a = format(Audio, (0, 0), 128, "mp4a");
            a.group = Some(group.into());
            a.language = Some(language.into());
            (a.main, a.described) = (main, described);
            f.push(a);
        }
        f[4].bitrate = Some(999_000);
        assert_eq!(pick(&f, None, false), [0, 3]);
    }

    #[test]
    fn protected_content_is_an_error() {
        let mut f = [
            format(Video, (1920, 1080), 5000, "avc1"),
            format(Video, (640, 360), 500, "avc1"),
            format(Audio, (0, 0), 128, "mp4a"),
        ];
        f[0].protected = true;
        assert_eq!(pick(&f, None, false), [1, 2]);
        f[2].protected = true;
        let none = Preferences::default();
        assert!(matches!(select(&f, none), Err(Error::Drm)));
        f[1].protected = true;
        f[2].protected = false;
        assert!(matches!(select(&f, none), Err(Error::Drm)));
    }

    #[test]
    fn container_depends_on_codecs() {
        let v = format(Video, (1, 1), 1, "avc1.64001f");
        let a = format(Audio, (0, 0), 1, "opus");
        assert!(fits_mp4(&[&v]));
        assert!(!fits_mp4(&[&v, &a]));
    }
}
