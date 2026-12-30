//! Download engine behind `okmp4`.
//!
//! The crate never prints. [`download`] reports what happens through a stream
//! of [`Event`]s, and the caller decides how to show them.
//!
//! `job` finds out what a link is and picks a path:
//!
//! - **A file** goes through `engine`, which shares its bytes among several
//!   connections (`plan`) and saves progress (`state`).
//! - **A stream** is described by `hls` or `dash` as a list of formats.
//!   `format` chooses, `segments` downloads the pieces, and `mux` joins them
//!   with ffmpeg, which `deps` finds or installs.
//! - **A web page** is read by `page`, and `search` checks which of the links it
//!   found are videos. The chosen one follows one of the paths above.
//!
//! - **A site that yt-dlp knows** is described by `ytdlp`. If it refuses the
//!   download, `delegate` has yt-dlp do it.
//!
//! In all of them, `pacer` decides how many connections to use and when to retry.

mod dash;
mod delegate;
mod deps;
mod engine;
mod error;
mod event;
mod failure;
mod format;
mod hls;
mod job;
mod link;
mod listing;
mod maintenance;
mod mux;
mod name;
mod pacer;
mod page;
mod plan;
mod probe;
mod search;
mod segments;
mod sniff;
mod state;
mod stream;
mod tuner;
mod update;
mod version;
mod ytdlp;

pub use error::Error;
pub use event::{Event, Notice};
pub use format::{FormatKind, Preferences};
pub use job::{Options, Outcome, download, list};
pub use link::VideoLink;
pub use listing::{Listing, PageVideo, StreamFormat};
pub use maintenance::{Installed, Program, Updated, inspect, update};
pub use update::Releases;
pub use ytdlp::SiteExtractor;
