//! Download engine behind `okmp4`.
//!
//! The crate never prints. [`download`] reports what happens through a stream
//! of [`Event`]s, and the caller decides how to show them.
//!
//! The pipeline for one URL is:
//!
//! 1. `probe` asks the server what the URL is and whether it supports ranges.
//! 2. `plan` splits the file into segments that workers can share.
//! 3. `engine` runs the workers, adapts their number and retries failures.
//! 4. `state` persists progress so that an interrupted download can resume.

mod engine;
mod error;
mod event;
mod name;
mod plan;
mod probe;
mod sniff;
mod state;
mod tuner;

pub use engine::{Options, Outcome, download};
pub use error::Error;
pub use event::{Event, Notice};
