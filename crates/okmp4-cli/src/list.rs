//! Prints the formats of a link as a table.

use std::fmt::Write;

use indicatif::HumanBytes;
use okmp4_core::{FormatKind, Listing, StreamFormat};

pub(crate) fn render(listing: &Listing) -> String {
    let formats = match listing {
        Listing::File { name, size } => {
            let size = size.map_or("unknown size".into(), |s| HumanBytes(s).to_string());
            return format!("{name} ({size}), single format\n");
        }
        Listing::Page(videos) => {
            let mut out = String::new();
            for video in videos {
                let mark = if video.selected { "*" } else { " " };
                let _ = writeln!(out, "{mark} {}", crate::menu::video_label(video));
            }
            return out + "\n* would be downloaded with --best\n";
        }
        Listing::Stream(formats) => formats,
        _ => return String::new(),
    };
    let header = [
        "",
        "TYPE",
        "RESOLUTION",
        "FPS",
        "BITRATE",
        "LANGUAGE",
        "CODECS",
    ];
    let mut rows = vec![header.map(String::from)];
    rows.extend(formats.iter().map(row));
    let width = |column: usize| rows.iter().map(|r| r[column].chars().count()).max();
    let widths: Vec<usize> = (0..header.len()).filter_map(width).collect();

    let mut out = String::new();
    for row in &rows {
        let mut line = String::new();
        for (cell, width) in row.iter().zip(&widths) {
            let _ = write!(line, "{cell:width$}  ");
        }
        out += line.trim_end();
        out.push('\n');
    }
    if formats.iter().any(|f| f.selected) {
        out += "\n* would be downloaded with these options\n";
    }
    out
}

fn row(f: &StreamFormat) -> [String; 7] {
    let kind = match f.kind {
        FormatKind::Video => "video",
        FormatKind::Audio => "audio",
        _ => "video+audio",
    };
    let resolution = match (f.width, f.height) {
        (Some(w), Some(h)) => format!("{w}x{h}"),
        _ => String::new(),
    };
    let codecs = f.codecs.join(", ");
    let codecs = if f.protected {
        format!("{codecs} (DRM)")
    } else {
        codecs
    };
    [
        if f.selected { "*" } else { "" }.into(),
        kind.into(),
        resolution,
        f.fps.map_or(String::new(), |fps| {
            let text = format!("{fps:.2}");
            text.trim_end_matches('0').trim_end_matches('.').into()
        }),
        f.bitrate
            .map_or(String::new(), |b| format!("{} kbps", b / 1000)),
        clean(f.language.as_deref().unwrap_or_default()),
        clean(&codecs),
    ]
}

/// The text comes from the server and must not control the terminal.
fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}
