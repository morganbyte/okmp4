//! Reads HLS playlists.

use m3u8_rs::{AlternativeMediaType, KeyMethod, MasterPlaylist, MediaPlaylist, Playlist};
use reqwest::Url;

use crate::Error;
use crate::format::{Format, FormatKind, Segment, SegmentKey, Source, Track, is_audio_codec};
use crate::stream::{MAX_SEGMENTS, resolve};

const INVALID: Error = Error::Unsupported("the HLS playlist is not valid");

/// m3u8-rs 6.0.1 discards `METHOD=NONE` keys that have no IV, which is how they
/// all are. Clear segments would then be "decrypted" into garbage.
fn with_iv(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for line in text.split_inclusive(|b| *b == b'\n') {
        let end = line.trim_ascii_end();
        let has = |word: &[u8]| end.windows(word.len()).any(|w| w == word);
        if end.starts_with(b"#EXT-X-KEY:") && has(b"METHOD=NONE") && !has(b"IV=") {
            out.extend_from_slice(end);
            out.extend_from_slice(b",IV=0x0\n");
        } else {
            out.extend_from_slice(line);
        }
    }
    out
}

/// Lists what a playlist offers. One without variants is its only format.
pub(crate) fn formats(text: &[u8], base: &Url) -> Result<Vec<Format>, Error> {
    match m3u8_rs::parse_playlist_res(&with_iv(text)).map_err(|_| INVALID)? {
        Playlist::MasterPlaylist(master) => from_master(&master, base),
        Playlist::MediaPlaylist(media) => {
            let (track, protected) = from_media(&media, base)?;
            Ok(vec![Format {
                protected,
                ..empty(FormatKind::Complete, Source::Track(track))
            }])
        }
    }
}

/// Reads the playlist of a format chosen from a master playlist.
pub(crate) fn track(text: &[u8], base: &Url) -> Result<Track, Error> {
    let media = m3u8_rs::parse_media_playlist_res(&with_iv(text)).map_err(|_| INVALID)?;
    match from_media(&media, base)? {
        (_, true) => Err(Error::Drm),
        (track, false) => Ok(track),
    }
}

fn empty(kind: FormatKind, source: Source) -> Format {
    Format {
        kind,
        width: None,
        height: None,
        fps: None,
        bitrate: None,
        codecs: Vec::new(),
        language: None,
        group: None,
        main: false,
        described: false,
        protected: false,
        source,
    }
}

fn from_master(master: &MasterPlaylist, base: &Url) -> Result<Vec<Format>, Error> {
    let mut formats = Vec::new();
    for v in master.variants.iter().filter(|v| !v.is_i_frame) {
        let codecs: Vec<String> = v
            .codecs
            .iter()
            .flat_map(|c| c.split(','))
            .map(|c| c.trim().to_owned())
            .filter(|c| !c.is_empty())
            .collect();
        let only_audio = v.resolution.is_none()
            && !codecs.is_empty()
            && codecs.iter().all(|c| is_audio_codec(c));
        // Some groups only label the audio that the variant already includes.
        let group = v.audio.clone().filter(|g| {
            let mut members = audio_of(master, g).peekable();
            members.peek().is_some() && members.all(|a| a.uri.is_some())
        });
        let kind = match (&group, only_audio) {
            (_, true) => FormatKind::Audio,
            (Some(_), _) => FormatKind::Video,
            (None, _) => FormatKind::Complete,
        };
        formats.push(Format {
            width: v.resolution.map(|r| r.width as u32),
            height: v.resolution.map(|r| r.height as u32),
            fps: v.frame_rate,
            bitrate: Some(v.average_bandwidth.unwrap_or(v.bandwidth)),
            codecs,
            // An audio variant must not pass for the audio of a video.
            group: if only_audio {
                Some("\0variant".into())
            } else {
                group
            },
            ..empty(kind, Source::Playlist(resolve(base, &v.uri)?))
        });
    }
    for a in &master.alternatives {
        let (AlternativeMediaType::Audio, Some(uri)) = (&a.media_type, &a.uri) else {
            continue;
        };
        formats.push(Format {
            language: a.language.clone(),
            group: Some(a.group_id.clone()),
            main: a.default,
            described: a
                .characteristics
                .as_ref()
                .is_some_and(|c| c.contains("describes-video")),
            ..empty(FormatKind::Audio, Source::Playlist(resolve(base, uri)?))
        });
    }
    Ok(formats)
}

fn audio_of<'a>(
    master: &'a MasterPlaylist,
    group: &'a str,
) -> impl Iterator<Item = &'a m3u8_rs::AlternativeMedia> {
    master
        .alternatives
        .iter()
        .filter(move |a| a.media_type == AlternativeMediaType::Audio && a.group_id == group)
}

/// Returns the track and whether it has DRM.
fn from_media(media: &MediaPlaylist, base: &Url) -> Result<(Track, bool), Error> {
    if !media.end_list {
        return Err(Error::Unsupported(
            "this is a live stream, which okmp4 cannot download",
        ));
    }
    if media.segments.is_empty() || media.segments.len() > MAX_SEGMENTS {
        return Err(INVALID);
    }
    let mut track = Track::default();
    let mut key = None;
    let mut map = None;
    // Where the previous range of the same resource ended.
    let mut previous: Option<(Url, u64)> = None;

    for (i, s) in media.segments.iter().enumerate() {
        let sequence = media.media_sequence + i as u64;
        if let Some(k) = &s.key {
            let identity = k
                .keyformat
                .as_ref()
                .is_none_or(|f| f.trim_matches('"') == "identity");
            key = match &k.method {
                KeyMethod::None => None,
                KeyMethod::AES128 if identity => {
                    let uri = k.uri.as_ref().ok_or(INVALID)?;
                    Some((resolve(base, uri)?, k.iv.as_deref().map(parse_iv)))
                }
                _ => return Ok((track, true)),
            };
        }
        let key_for = |sequence: u64| -> Result<Option<SegmentKey>, Error> {
            let Some((url, iv)) = &key else {
                return Ok(None);
            };
            let iv = match iv {
                Some(iv) => iv.ok_or(INVALID)?,
                None => u128::from(sequence).to_be_bytes(),
            };
            Ok(Some(SegmentKey {
                url: url.clone(),
                iv,
            }))
        };

        if let Some(m) = &s.map {
            let url = resolve(base, &m.uri)?;
            let range = m.byte_range.as_ref().map(|r| {
                let start = r.offset.unwrap_or(0);
                (start, start.saturating_add(r.length))
            });
            let id = (url.clone(), range);
            if map.as_ref().is_some_and(|m| *m != id) {
                return Err(Error::Unsupported(
                    "the stream changes format midway, which okmp4 does not support",
                ));
            }
            if map.is_none() {
                map = Some(id);
                track.segments.push(Segment {
                    url,
                    range,
                    seconds: 0.0,
                    key: key_for(sequence)?,
                    optional: false,
                });
            }
        }

        let url = resolve(base, &s.uri)?;
        let range = match &s.byte_range {
            None => None,
            Some(r) => {
                let start = match (&r.offset, &previous) {
                    (Some(offset), _) => *offset,
                    (None, Some((last, end))) if *last == url => *end,
                    (None, _) => 0,
                };
                let end = start.checked_add(r.length).ok_or(INVALID)?;
                previous = Some((url.clone(), end));
                Some((start, end))
            }
        };
        track.discontinuous |= s.discontinuity;
        track.segments.push(Segment {
            url,
            range,
            seconds: f64::from(s.duration).max(0.0),
            key: key_for(sequence)?,
            optional: false,
        });
    }
    Ok((track, false))
}

fn parse_iv(text: &str) -> Option<[u8; 16]> {
    let text = text.trim_matches('"');
    let hex = text.strip_prefix("0x").or(text.strip_prefix("0X"))?;
    Some(u128::from_str_radix(hex, 16).ok()?.to_be_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::{Preferences, select};

    fn base() -> Url {
        Url::parse("https://x.io/v/master.m3u8?t=1").unwrap()
    }

    const MASTER: &str = r#"#EXTM3U
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="a",NAME="Deutsch",LANGUAGE="de",URI="de.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="a",NAME="English",LANGUAGE="en",DEFAULT=YES,URI="en.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="in",NAME="English",LANGUAGE="en",DEFAULT=YES
#EXT-X-STREAM-INF:BANDWIDTH=900000,CODECS="avc1.64001f,mp4a.40.2",RESOLUTION=1280x720,AUDIO="a"
hd.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=300000,CODECS="avc1.64001f,mp4a.40.2",RESOLUTION=640x360,AUDIO="in"
/sd.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=64000,CODECS="mp4a.40.2"
audio.m3u8
#EXT-X-I-FRAME-STREAM-INF:BANDWIDTH=9900000,RESOLUTION=1920x1080,URI="iframe.m3u8"
"#;

    #[test]
    fn reads_master_playlists() {
        let f = formats(MASTER.as_bytes(), &base()).unwrap();
        let kinds: Vec<_> = f.iter().map(|f| f.kind).collect();
        use FormatKind::{Audio, Complete, Video};
        assert_eq!(kinds, [Video, Complete, Audio, Audio, Audio]);
        assert_eq!(select(&f, Preferences::default()).unwrap(), [0, 4]);
        let Source::Playlist(url) = &f[1].source else {
            panic!()
        };
        assert_eq!(url.as_str(), "https://x.io/sd.m3u8");
    }

    fn media(body: &str) -> Result<Track, Error> {
        track(
            format!("#EXTM3U\n#EXT-X-TARGETDURATION:4\n{body}").as_bytes(),
            &base(),
        )
    }

    #[test]
    fn reads_ranges_and_maps() {
        let t = media(
            "#EXT-X-MAP:URI=\"a.mp4\",BYTERANGE=\"100@0\"\n#EXTINF:4,\n\
             #EXT-X-BYTERANGE:50@100\na.mp4\n#EXTINF:4,\n#EXT-X-BYTERANGE:60\na.mp4\n\
             #EXT-X-ENDLIST\n",
        )
        .unwrap();
        let ranges: Vec<_> = t.segments.iter().map(|s| s.range.unwrap()).collect();
        assert_eq!(ranges, [(0, 100), (100, 150), (150, 210)]);
    }

    #[test]
    fn keys_apply_until_the_next_one() {
        let t = media(
            "#EXT-X-MEDIA-SEQUENCE:7\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:4,\n1.ts\n\
             #EXTINF:4,\n2.ts\n#EXT-X-KEY:METHOD=AES-128,URI=\"k2\",IV=0x0A\n#EXTINF:4,\n3.ts\n\
             #EXT-X-KEY:METHOD=NONE\n#EXTINF:4,\n4.ts\n#EXT-X-ENDLIST\n",
        )
        .unwrap();
        let ivs: Vec<_> = t
            .segments
            .iter()
            .map(|s| s.key.as_ref().map(|k| (k.url.path(), k.iv[15])))
            .collect();
        let k = Some;
        assert_eq!(
            ivs,
            [k(("/v/k", 7)), k(("/v/k", 8)), k(("/v/k2", 10)), None]
        );
    }

    #[test]
    fn rejects_drm_live_and_hostile_playlists() {
        for key in [
            "METHOD=SAMPLE-AES,URI=\"skd://x\",KEYFORMAT=\"com.apple.streamingkeydelivery\"",
            "METHOD=AES-128,URI=\"k\",KEYFORMAT=\"com.widevine\"",
        ] {
            let r = media(&format!(
                "#EXT-X-KEY:{key}\n#EXTINF:4,\n1.ts\n#EXT-X-ENDLIST\n"
            ));
            assert!(matches!(r, Err(Error::Drm)), "{r:?}");
        }
        assert!(matches!(
            media("#EXTINF:4,\n1.ts\n"),
            Err(Error::Unsupported(_))
        ));
        let local = media("#EXTINF:4,\nfile:///etc/passwd\n#EXT-X-ENDLIST\n");
        assert!(matches!(local, Err(Error::Unsupported(_))));
    }
}
