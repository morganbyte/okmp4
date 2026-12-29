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
//!
//! In both, `pacer` decides how many connections to use and when to retry.

mod dash;
mod deps;
mod engine;
mod error;
mod event;
mod failure;
mod format;
mod hls;
mod job;
mod listing;
mod mux;
mod name;
mod pacer;
mod plan;
mod probe;
mod segments;
mod sniff;
mod state;
mod stream;
mod tuner;

pub use error::Error;
pub use event::{Event, Notice};
pub use format::{FormatKind, Preferences};
pub use job::{Options, Outcome, download, list};
pub use listing::{Listing, StreamFormat};
