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

/// Asks for one of the videos of a page, unless there is only one.
pub(crate) fn ask_video(videos: &[PageVideo]) -> Option<&PageVideo> {
    if let [only] = videos {
        return Some(only);
    }
    let labels: Vec<String> = videos.iter().map(video_label).collect();
    let selected = videos.iter().position(|v| v.selected).unwrap_or(0);
    let prompt = format!("This page has {} videos. Which one?", videos.len());
    Some(&videos[select(&prompt, &labels, selected)?])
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
