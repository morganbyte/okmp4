//! Reads DASH manifests.

use reqwest::Url;
use roxmltree::{Document, Node};

use crate::Error;
use crate::format::{Format, FormatKind, Segment, Source, Track};
use crate::stream::{MAX_SEGMENTS, resolve};

const INVALID: Error = Error::Unsupported("the DASH manifest is not valid");

pub(crate) fn formats(text: &[u8], base: &Url) -> Result<Vec<Format>, Error> {
    let text = String::from_utf8_lossy(text);
    let doc = Document::parse(text.trim_start_matches('\u{feff}')).map_err(|_| INVALID)?;
    let mpd = doc.root_element();
    if mpd.attribute("type") == Some("dynamic") {
        return Err(Error::Unsupported(
            "this is a live stream, which okmp4 cannot download",
        ));
    }
    let mut periods = children(mpd, "Period");
    let period = periods.next().ok_or(INVALID)?;
    if periods.next().is_some() {
        return Err(Error::Unsupported(
            "the stream has several periods, which okmp4 does not support",
        ));
    }
    let duration = period
        .attribute("duration")
        .or(mpd.attribute("mediaPresentationDuration"))
        .and_then(parse_duration);
    let base = base_url(period, &base_url(mpd, base)?)?;

    let mut formats = Vec::new();
    for set in children(period, "AdaptationSet") {
        let trick_play = children(set, "EssentialProperty").any(|p| {
            p.attribute("schemeIdUri")
                .is_some_and(|s| s.contains("trickmode"))
        });
        if trick_play {
            continue;
        }
        let base = base_url(set, &base)?;
        for representation in children(set, "Representation") {
            let levels = [representation, set, period];
            let Some(kind) = kind(&levels) else { continue };
            let mut format = describe(&levels, kind);
            let context = Context {
                levels,
                base: base_url(representation, &base)?,
                duration,
            };
            format.source = Source::Track(context.track()?);
            formats.push(format);
        }
    }
    Ok(formats)
}

fn children<'a, 'i>(node: Node<'a, 'i>, name: &'a str) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children()
        .filter(move |n| n.is_element() && n.tag_name().name() == name)
}

/// The first value found from the innermost element outwards.
fn inherited<'a>(levels: &[Node<'a, '_>], name: &str) -> Option<&'a str> {
    levels.iter().find_map(|n| n.attribute(name))
}

fn base_url(node: Node, base: &Url) -> Result<Url, Error> {
    match children(node, "BaseURL").next().and_then(|n| n.text()) {
        Some(url) => resolve(base, url.trim()),
        None => Ok(base.clone()),
    }
}

fn kind(levels: &[Node]) -> Option<FormatKind> {
    let kind = inherited(levels, "contentType")
        .or_else(|| inherited(levels, "mimeType")?.split('/').next())?;
    match kind {
        "video" => Some(FormatKind::Video),
        "audio" => Some(FormatKind::Audio),
        _ => None,
    }
}

fn describe(levels: &[Node; 3], kind: FormatKind) -> Format {
    let set = levels[1];
    let role = |value: &str| {
        ["Role", "Accessibility"]
            .iter()
            .flat_map(|n| children(set, n))
            .any(|r| r.attribute("value") == Some(value))
    };
    let number = |name| inherited(levels, name).and_then(|v| v.parse().ok());
    Format {
        kind,
        width: number("width"),
        height: number("height"),
        fps: inherited(levels, "frameRate").and_then(parse_ratio),
        bitrate: levels[0]
            .attribute("bandwidth")
            .and_then(|b| b.parse().ok()),
        codecs: inherited(levels, "codecs")
            .iter()
            .flat_map(|c| c.split(','))
            .map(|c| c.trim().to_owned())
            .collect(),
        language: set.attribute("lang").map(Into::into),
        group: None,
        main: role("main"),
        described: role("description"),
        protected: levels[..2]
            .iter()
            .any(|n| children(*n, "ContentProtection").next().is_some()),
        source: Source::Track(Track::default()),
    }
}

/// Everything needed to list the segments of a representation.
struct Context<'a, 'i> {
    levels: [Node<'a, 'i>; 3],
    base: Url,
    duration: Option<f64>,
}

impl<'a> Context<'a, '_> {
    fn track(&self) -> Result<Track, Error> {
        let templates = self.elements("SegmentTemplate");
        let lists = self.elements("SegmentList");
        let segments = if !templates.is_empty() {
            self.template_segments(&templates)?
        } else if !lists.is_empty() {
            self.list_segments(&lists)?
        } else {
            // One file. Any SegmentBase only indexes it for players.
            vec![self.segment(self.base.clone(), None, self.duration.unwrap_or(1.0))]
        };
        Ok(Track {
            segments,
            discontinuous: false,
            identity: None,
        })
    }

    fn elements(&self, name: &'a str) -> Vec<Node<'a, '_>> {
        self.levels
            .iter()
            .filter_map(|l| children(*l, name).next())
            .collect()
    }

    fn segment(&self, url: Url, range: Option<(u64, u64)>, seconds: f64) -> Segment {
        Segment {
            url,
            range,
            seconds,
            key: None,
            optional: false,
        }
    }

    fn template_segments(&self, templates: &[Node]) -> Result<Vec<Segment>, Error> {
        let mut segments = Vec::new();
        let expand = |template: &str, number, time| -> Result<Url, Error> {
            resolve(
                &self.base,
                &self.fill(template, number, time).ok_or(INVALID)?,
            )
        };
        if let Some(init) = inherited(templates, "initialization") {
            segments.push(self.segment(expand(init, 0, 0)?, None, 0.0));
        } else if let Some(init) = templates.iter().find_map(|t| self.init(*t).transpose()) {
            segments.push(init?);
        }
        let media = inherited(templates, "media").ok_or(INVALID)?;
        let first: u64 = parse_or(inherited(templates, "startNumber"), 1)?;
        let (times, exact) = self.times(templates)?;
        let count = times.len();
        for (i, (time, seconds)) in times.into_iter().enumerate() {
            let number = first.checked_add(i as u64).ok_or(INVALID)?;
            let mut segment = self.segment(expand(media, number, time)?, None, seconds);
            segment.optional = !exact && i + 1 == count;
            segments.push(segment);
        }
        Ok(segments)
    }

    fn list_segments(&self, lists: &[Node]) -> Result<Vec<Segment>, Error> {
        let mut segments = Vec::new();
        if let Some(init) = lists.iter().find_map(|l| self.init(*l).transpose()) {
            segments.push(init?);
        }
        let timescale: f64 = parse_or(inherited(lists, "timescale"), 1.0)?;
        let duration: f64 = parse_or(inherited(lists, "duration"), 0.0)?;
        for s in children(lists[0], "SegmentURL") {
            let url = match s.attribute("media") {
                Some(media) => resolve(&self.base, media)?,
                None => self.base.clone(),
            };
            let range = s.attribute("mediaRange").map(parse_range).transpose()?;
            segments.push(self.segment(url, range, (duration / timescale).max(0.1)));
        }
        Ok(segments)
    }

    /// Reads an `Initialization` element.
    fn init(&self, parent: Node) -> Result<Option<Segment>, Error> {
        let Some(node) = children(parent, "Initialization").next() else {
            return Ok(None);
        };
        let url = match node.attribute("sourceURL") {
            Some(url) => resolve(&self.base, url)?,
            None => self.base.clone(),
        };
        let range = node.attribute("range").map(parse_range).transpose()?;
        Ok(Some(self.segment(url, range, 0.0)))
    }

    /// Start time, in timescale units, and duration in seconds of each segment.
    /// Also tells whether the count is certain.
    fn times(&self, templates: &[Node]) -> Result<(Vec<(u64, f64)>, bool), Error> {
        let timescale: u64 = parse_or(inherited(templates, "timescale"), 1)?;
        if timescale == 0 {
            return Err(INVALID);
        }
        let seconds = |units: u64| units as f64 / timescale as f64;
        let mut times = Vec::new();

        let timeline = templates
            .iter()
            .find_map(|t| children(*t, "SegmentTimeline").next());
        if let Some(timeline) = timeline {
            let entries: Vec<_> = children(timeline, "S").collect();
            let offset: u64 = parse_or(inherited(templates, "presentationTimeOffset"), 0)?;
            let mut time = 0_u64;
            for (i, s) in entries.iter().enumerate() {
                time = parse_or(s.attribute("t"), time)?;
                let d: u64 = s
                    .attribute("d")
                    .and_then(|d| d.parse().ok())
                    .ok_or(INVALID)?;
                let repeat: i64 = parse_or(s.attribute("r"), 0)?;
                if d == 0 {
                    return Err(INVALID);
                }
                let count = if repeat >= 0 {
                    repeat as u64 + 1
                } else {
                    // Repeats until the next entry or the end of the period.
                    let next = entries
                        .get(i + 1)
                        .and_then(|n| n.attribute("t")?.parse().ok());
                    let end = || Some(offset + (self.duration? * timescale as f64) as u64);
                    let end = next.or_else(end).ok_or(INVALID)?;
                    end.saturating_sub(time).div_ceil(d)
                };
                if count > (MAX_SEGMENTS - times.len()) as u64 {
                    return Err(INVALID);
                }
                for _ in 0..count {
                    times.push((time, seconds(d)));
                    time = time.checked_add(d).ok_or(INVALID)?;
                }
            }
            return Ok((times, true));
        }

        let d: u64 = parse_or(inherited(templates, "duration"), 0)?;
        let total = self.duration.ok_or(INVALID)?;
        if d == 0 {
            return Err(INVALID);
        }
        let count = (total / seconds(d)).ceil();
        if !(1.0..=MAX_SEGMENTS as f64).contains(&count) {
            return Err(INVALID);
        }
        times.extend((0..count as u64).map(|i| (i * d, seconds(d))));
        Ok((times, false))
    }

    /// Replaces `$Name$` and `$Name%05d$` in a template.
    fn fill(&self, template: &str, number: u64, time: u64) -> Option<String> {
        let mut out = String::new();
        for (i, part) in template.split('$').enumerate() {
            if i % 2 == 0 {
                out += part;
                continue;
            }
            let (name, width) = match part.split_once('%') {
                Some((name, format)) => (name, format.strip_suffix('d')?.parse().ok()?),
                None => (part, 1_usize),
            };
            let width = width.min(32);
            match name {
                "" => out.push('$'),
                "RepresentationID" => out += self.levels[0].attribute("id")?,
                "Bandwidth" => out += self.levels[0].attribute("bandwidth")?,
                "Number" => out += &format!("{number:0width$}"),
                "Time" => out += &format!("{time:0width$}"),
                _ => return None,
            }
        }
        Some(out)
    }
}

fn parse_or<T: std::str::FromStr>(text: Option<&str>, default: T) -> Result<T, Error> {
    text.map_or(Ok(default), |t| t.trim().parse().map_err(|_| INVALID))
}

/// `first-last`, inclusive.
fn parse_range(text: &str) -> Result<(u64, u64), Error> {
    let (start, end) = text.split_once('-').ok_or(INVALID)?;
    let (start, end): (u64, u64) = (parse_or(Some(start), 0)?, parse_or(Some(end), 0)?);
    let end = end.checked_add(1).filter(|e| *e > start).ok_or(INVALID)?;
    Ok((start, end))
}

/// `30` or `30000/1001`.
fn parse_ratio(text: &str) -> Option<f64> {
    let (a, b) = text.split_once('/').unwrap_or((text, "1"));
    let ratio = a.parse::<f64>().ok()? / b.parse::<f64>().ok()?;
    ratio.is_finite().then_some(ratio)
}

/// ISO 8601 duration in seconds, such as `PT1H2M3.5S`.
fn parse_duration(text: &str) -> Option<f64> {
    let (date, time) = text
        .strip_prefix('P')?
        .split_once('T')
        .unwrap_or((&text[1..], ""));
    let mut total = 0.0;
    for (part, units) in [
        (date, &[('D', 86400.0)][..]),
        (time, &[('H', 3600.0), ('M', 60.0), ('S', 1.0)]),
    ] {
        let mut rest = part;
        while !rest.is_empty() {
            let end = rest.find(|c: char| c.is_ascii_alphabetic())?;
            let unit = rest[end..].chars().next()?;
            let factor = units.iter().find(|(u, _)| *u == unit)?.1;
            total += rest[..end].parse::<f64>().ok()? * factor;
            rest = &rest[end + 1..];
        }
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::{Preferences, select};

    fn parse(body: &str) -> Result<Vec<Format>, Error> {
        let text = format!(
            "<?xml version=\"1.0\"?><MPD xmlns=\"urn:mpeg:dash:schema:mpd:2011\" \
             mediaPresentationDuration=\"PT10S\"><BaseURL>media/</BaseURL>{body}</MPD>"
        );
        formats(
            text.as_bytes(),
            &Url::parse("https://x.io/a/m.mpd").unwrap(),
        )
    }

    fn paths(f: &Format) -> Vec<String> {
        let Source::Track(t) = &f.source else {
            panic!()
        };
        t.segments.iter().map(|s| s.url.path().into()).collect()
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("PT634.566S"), Some(634.566));
        assert_eq!(parse_duration("P1DT1H2M3S"), Some(90123.0));
        assert_eq!(parse_duration("PT0H12M14.000S"), Some(734.0));
        assert_eq!(parse_duration("nope"), None);
    }

    #[test]
    fn numbered_templates() {
        let f = parse(
            r#"<Period><AdaptationSet contentType="video">
            <SegmentTemplate timescale="10" duration="40" startNumber="5"
              initialization="$RepresentationID$/i.mp4" media="$RepresentationID$/$Number%03d$.m4s"/>
            <Representation id="v1" bandwidth="1" width="640" height="360" codecs="avc1"
              frameRate="30000/1001"/>
            </AdaptationSet></Period>"#,
        )
        .unwrap();
        let v = "/a/media/v1";
        let expected = ["i.mp4", "005.m4s", "006.m4s", "007.m4s"].map(|n| format!("{v}/{n}"));
        assert_eq!(paths(&f[0]), expected);
        let Source::Track(t) = &f[0].source else {
            panic!()
        };
        // 10 seconds in pieces of 4: the last one may not exist.
        assert!(t.segments[3].optional && !t.segments[2].optional);
        assert!((f[0].fps.unwrap() - 29.97).abs() < 0.01);
    }

    #[test]
    fn timelines() {
        let f = parse(
            r#"<Period><AdaptationSet mimeType="audio/mp4">
            <SegmentTemplate timescale="1" media="$Time$.m4s"><SegmentTimeline>
              <S t="0" d="2" r="1"/><S d="3" r="-1"/></SegmentTimeline></SegmentTemplate>
            <Representation id="a"/></AdaptationSet></Period>"#,
        )
        .unwrap();
        let expected = ["0", "2", "4", "7"].map(|n| format!("/a/media/{n}.m4s"));
        assert_eq!(paths(&f[0]), expected);
    }

    #[test]
    fn single_files_lists_and_protection() {
        let f = parse(
            r#"<Period>
            <AdaptationSet contentType="video"><ContentProtection schemeIdUri="x"/>
              <Representation id="p" width="1920" height="1080"/></AdaptationSet>
            <AdaptationSet contentType="video"><Representation id="v" width="640" height="360">
              <BaseURL>v.mp4</BaseURL><SegmentBase indexRange="1-2"/></Representation></AdaptationSet>
            <AdaptationSet contentType="audio"><Representation id="a"><SegmentList duration="5">
              <Initialization sourceURL="i"/><SegmentURL media="1" mediaRange="0-9"/>
              </SegmentList></Representation></AdaptationSet>
            <AdaptationSet contentType="text"><Representation id="t"/></AdaptationSet>
            </Period>"#,
        )
        .unwrap();
        assert_eq!(f.len(), 3);
        assert!(f[0].protected);
        assert_eq!(select(&f, Preferences::default()).unwrap(), [1, 2]);
        assert_eq!(paths(&f[1]), ["/a/media/v.mp4"]);
        assert_eq!(paths(&f[2]), ["/a/media/i", "/a/media/1"]);
    }

    #[test]
    fn rejects_what_it_cannot_handle() {
        assert!(parse("<Period/><Period/>").is_err());
        assert!(parse("").is_err());
        // Billions of segments must not exhaust the memory.
        let huge = r#"<Period><AdaptationSet contentType="video"><SegmentTemplate media="$Time$"
            ><SegmentTimeline><S d="1" r="9000000000"/></SegmentTimeline></SegmentTemplate>
            <Representation id="a"/></AdaptationSet></Period>"#;
        assert!(parse(huge).is_err());
    }
}
