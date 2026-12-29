//! Lets the user choose a quality with the arrow keys.

use std::collections::BTreeSet;
use std::io::{IsTerminal, stderr, stdin};

use dialoguer::Select;
use dialoguer::theme::SimpleTheme;
use indicatif::HumanBytes;
use okmp4_core::{FormatKind, Listing, PageVideo, Preferences, StreamFormat};

#[derive(Debug, PartialEq)]
pub(crate) struct Choice {
    label: String,
    preferences: Preferences,
}

/// Whether there is someone to ask.
pub(crate) fn is_possible() -> bool {
    stdin().is_terminal() && stderr().is_terminal()
}

/// What to offer. Empty when there is nothing to choose.
pub(crate) fn choices(listing: &Listing) -> Vec<Choice> {
    let Listing::Stream(formats) = listing else {
        return Vec::new();
    };
    let usable: Vec<&StreamFormat> = formats.iter().filter(|f| !f.protected).collect();
    let videos: Vec<&StreamFormat> = usable
        .iter()
        .copied()
        .filter(|f| f.kind != FormatKind::Audio)
        .collect();
    if videos.is_empty() {
        return Vec::new();
    }

    let qualities: BTreeSet<u32> = videos.iter().filter_map(|f| quality(f)).collect();
    let mut choices = Vec::new();
    let mut add = |label: String, preferences| choices.push(Choice { label, preferences });
    let best = qualities.last().map(|q| format!(" ({})", name(*q)));
    add(
        format!("Best quality{}", best.unwrap_or_default()),
        Preferences::default(),
    );
    for q in qualities.iter().rev().skip(1) {
        let max = Preferences {
            max: Some(*q),
            ..Preferences::default()
        };
        add(name(*q), max);
    }
    let codecs = videos.iter().flat_map(|f| &f.codecs);
    // Pointless when everything is H.264 already.
    if codecs.clone().any(|c| c.starts_with("avc")) && codecs.clone().any(|c| is_newer(c)) {
        let compat = Preferences {
            compat: true,
            ..Preferences::default()
        };
        add("Most compatible (plays on any device)".into(), compat);
    }
    if usable.iter().any(|f| f.kind != FormatKind::Video) {
        let audio_only = Preferences {
            audio_only: true,
            ..Preferences::default()
        };
        add("Audio only".into(), audio_only);
    }
    choices
}

fn quality(f: &StreamFormat) -> Option<u32> {
    Some(f.width?.min(f.height?))
}

fn is_newer(codec: &str) -> bool {
    ["hvc", "hev", "vp", "av01", "dv", "ac-3", "ec-3"]
        .iter()
        .any(|p| codec.starts_with(p))
}

fn name(quality: u32) -> String {
    let alias = match quality {
        4320 => "8K",
        2160 => "4K",
        1440 => "2K",
        1080 => "Full HD",
        720 => "HD",
        _ => return format!("{quality}p"),
    };
    format!("{quality}p {alias}")
}

/// Asks for a quality. Returns `None` if the user gives up.
pub(crate) fn ask(choices: &[Choice]) -> Option<Preferences> {
    let labels: Vec<&str> = choices.iter().map(|c| c.label.as_str()).collect();
    let index = select("What do you want to download?", &labels, 0)?;
    Some(choices[index].preferences)
}

/// What was chosen in a page.
#[derive(Debug, PartialEq)]
pub(crate) struct Picked {
    /// Position in the list of videos.
    pub index: usize,
    /// Nothing else to ask, because the quality is already decided.
    pub preferences: Option<Preferences>,
}

#[derive(Debug, PartialEq)]
enum Action {
    Take(Picked),
    /// Choose among the versions of the videos at these positions.
    Open(Vec<usize>),
    Others,
}

/// Asks for a video of a page and, if they are separate, for its quality.
/// With `automatic`, the best allowed version is taken without asking.
pub(crate) fn ask_video(videos: &[PageVideo], automatic: bool) -> Option<Picked> {
    let all: Vec<usize> = (0..videos.len()).collect();
    let mut groups: Vec<Vec<usize>> = all
        .chunk_by(|a, b| videos[*a].video == videos[*b].video)
        .map(<[usize]>::to_vec)
        .collect();
    let mut versions = Vec::new();
    if videos[0].main || groups.len() == 1 {
        versions = groups.remove(0);
    }
    loop {
        let (prompt, menu) = if versions.is_empty() {
            let prompt = format!("This page has {} videos. Which one?", groups.len());
            (prompt, video_menu(videos, &groups))
        } else {
            let prompt = "What do you want to download?".to_owned();
            (prompt, version_menu(videos, &versions, groups.len()))
        };
        let index = match menu.as_slice() {
            [_] => 0,
            _ if automatic && !versions.is_empty() => 0,
            _ => {
                let labels: Vec<&str> = menu.iter().map(|(label, _)| label.as_str()).collect();
                select(&prompt, &labels, 0)?
            }
        };
        match menu.into_iter().nth(index)?.1 {
            Action::Take(picked) => return Some(picked),
            Action::Open(chosen) => {
                versions = chosen;
                groups.clear();
            }
            Action::Others => versions.clear(),
        }
    }
}

/// One entry per video.
fn video_menu(videos: &[PageVideo], groups: &[Vec<usize>]) -> Vec<(String, Action)> {
    groups
        .iter()
        .map(|group| {
            let best = &videos[group[0]];
            let label = match group.len() {
                1 => video_label(best),
                n => format!("{}, {n} versions", video_label(best)),
            };
            (label, Action::Open(group.clone()))
        })
        .collect()
}

/// One entry per quality, plus the way to the other videos.
fn version_menu(videos: &[PageVideo], versions: &[usize], others: usize) -> Vec<(String, Action)> {
    let mut menu = Vec::new();
    let mut seen = BTreeSet::new();
    for &index in versions {
        let video = &videos[index];
        let label = match video.quality {
            // The best one of each quality goes first.
            Some(q) if !seen.insert(q) => continue,
            Some(q) if menu.is_empty() => format!("Best quality ({})", name(q)),
            Some(q) => name(q),
            None => video_label(video),
        };
        let preferences = video.quality.map(|_| Preferences::default());
        let picked = Picked { index, preferences };
        menu.push((label, Action::Take(picked)));
    }
    let first = &videos[versions[0]];
    // With a single version, the formats of the stream are asked later.
    if menu.len() > 1 && first.stream && first.quality.is_some() {
        let audio_only = Preferences {
            audio_only: true,
            ..Preferences::default()
        };
        let picked = Picked {
            index: versions[0],
            preferences: Some(audio_only),
        };
        menu.push(("Audio only".into(), Action::Take(picked)));
    }
    if others > 0 {
        menu.push((
            format!("Other videos in this page ({others})"),
            Action::Others,
        ));
    }
    menu
}

pub(crate) fn video_label(video: &PageVideo) -> String {
    let detail = match video.size {
        _ if video.stream => "stream".to_owned(),
        Some(size) => HumanBytes(size).to_string(),
        None => "unknown size".to_owned(),
    };
    // Long titles would wrap and break the menu.
    let name: String = match video.label.chars().count() {
        0..=70 => video.label.clone(),
        n => {
            let start: String = video.label.chars().take(38).collect();
            let end: String = video.label.chars().skip(n - 29).collect();
            format!("{start}...{end}")
        }
    };
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    format!("{name} ({detail})")
}

fn select<T: std::fmt::Display>(prompt: &str, labels: &[T], default: usize) -> Option<usize> {
    Select::with_theme(&SimpleTheme)
        .with_prompt(format!("{prompt} (arrows and Enter, Esc to cancel)"))
        .items(labels)
        .default(default)
        .max_length(12)
        .report(false)
        .interact_opt()
        .ok()?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn format(kind: FormatKind, height: u32, codec: &str) -> StreamFormat {
        StreamFormat {
            kind,
            width: (height > 0).then_some(height * 16 / 9),
            height: (height > 0).then_some(height),
            fps: None,
            bitrate: None,
            codecs: vec![codec.into()],
            language: None,
            protected: false,
            selected: false,
        }
    }

    fn labels(formats: Vec<StreamFormat>) -> Vec<String> {
        let choices = choices(&Listing::Stream(formats));
        choices.into_iter().map(|c| c.label).collect()
    }

    #[test]
    fn offers_each_quality_once_from_best_to_worst() {
        use FormatKind::{Audio, Video};
        let offered = labels(vec![
            format(Video, 360, "avc1"),
            format(Video, 1080, "avc1"),
            format(Video, 2160, "av01"),
            format(Video, 1080, "av01"),
            format(Audio, 0, "mp4a"),
        ]);
        let expected = [
            "Best quality (2160p 4K)",
            "1080p Full HD",
            "360p",
            "Most compatible (plays on any device)",
            "Audio only",
        ];
        assert_eq!(offered, expected);
    }

    fn found(video: usize, quality: Option<u32>, stream: bool) -> PageVideo {
        PageVideo {
            link: "https://x.io/a.mp4".parse().unwrap(),
            name: String::new(),
            label: format!("v{video}"),
            size: (!stream).then_some(1024),
            stream,
            video,
            quality,
            main: video == 0,
            selected: false,
        }
    }

    #[test]
    fn shows_qualities_of_the_main_video_and_hides_the_rest() {
        let videos = [
            found(0, Some(1080), true),
            found(0, Some(240), false),
            found(0, Some(240), true),
            found(1, Some(180), false),
        ];
        let menu = version_menu(&videos, &[0, 1, 2], 1);
        let labels: Vec<_> = menu.iter().map(|(label, _)| label.as_str()).collect();
        let expected = [
            "Best quality (1080p Full HD)",
            "240p",
            "Audio only",
            "Other videos in this page (1)",
        ];
        assert_eq!(labels, expected);
        let picked = ask_video(&videos, true).unwrap();
        assert_eq!(picked.index, 0);
    }

    #[test]
    fn a_single_stream_still_asks_for_its_formats() {
        let picked = ask_video(&[found(0, None, true)], false).unwrap();
        assert_eq!((picked.index, picked.preferences), (0, None));
    }

    #[test]
    fn galleries_list_one_entry_per_video() {
        let videos = [
            found(1, Some(720), false),
            found(1, Some(360), false),
            found(2, None, true),
        ];
        let menu = video_menu(&videos, &[vec![0, 1], vec![2]]);
        let labels: Vec<_> = menu.iter().map(|(label, _)| label.as_str()).collect();
        assert_eq!(labels, ["v1 (1.00 KiB), 2 versions", "v2 (stream)"]);
    }

    #[test]
    fn does_not_ask_without_alternatives() {
        let file = Listing::File {
            name: "a.mp4".into(),
            size: None,
        };
        assert!(choices(&file).is_empty());
        let mut drm = format(FormatKind::Video, 1080, "avc1");
        drm.protected = true;
        assert!(labels(vec![drm]).is_empty());
    }
}
