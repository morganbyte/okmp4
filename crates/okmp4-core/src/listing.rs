use crate::{FormatKind, VideoLink};

/// What a link offers.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Listing {
    /// A single file, with nothing to choose.
    File {
        /// Suggested name.
        name: String,
        /// Size in bytes, when known.
        size: Option<u64>,
    },
    /// A stream with one or more formats.
    Stream(Vec<StreamFormat>),
    /// A web page with one or more videos. Never empty. The versions of a video
    /// are together, from best to worst, and the main video goes first.
    Page(Vec<PageVideo>),
}

/// A video found in a web page.
#[derive(Debug, Clone)]
pub struct PageVideo {
    /// Pass it to [`download`](crate::download) or [`list`](crate::list).
    pub link: VideoLink,
    /// Suggested file name. Without extension for streams.
    pub name: String,
    /// Short text that tells it apart from the others in the page.
    pub label: String,
    /// Size in bytes, when known.
    pub size: Option<u64>,
    /// Whether it is a stream, which may have several qualities.
    pub stream: bool,
    /// Equal for the entries that are versions of the same video.
    pub video: usize,
    /// Resolution of this version, as in 1080p, if the page tells it.
    pub quality: Option<u32>,
    /// Belongs to the video the page is about, if there is a clear one.
    pub main: bool,
    /// Would be downloaded if the page itself was given to `download`.
    pub selected: bool,
}

/// One version of a stream.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamFormat {
    /// What it contains.
    pub kind: FormatKind,
    /// Width in pixels.
    pub width: Option<u32>,
    /// Height in pixels.
    pub height: Option<u32>,
    /// Frames per second.
    pub fps: Option<f64>,
    /// Average bits per second, as declared by the stream.
    pub bitrate: Option<u64>,
    /// Codecs in RFC 6381 notation, such as `avc1.64001f`.
    pub codecs: Vec<String>,
    /// Language of the audio.
    pub language: Option<String>,
    /// Encrypted with DRM, so it cannot be downloaded.
    pub protected: bool,
    /// Would be downloaded with the given preferences.
    pub selected: bool,
}
