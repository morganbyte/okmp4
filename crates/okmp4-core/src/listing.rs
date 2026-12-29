use crate::FormatKind;

/// What a link offers.
#[derive(Debug, Clone, PartialEq)]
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
}

/// One version of a stream.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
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
