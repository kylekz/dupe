//! dupe's engine: finds duplicate photos and videos, decides which copy to
//! keep, and moves the rest to a trash folder. No UI in here.
//!
//! The flow: [`session::run_scan`] → [`plan::build_plan`] → [`trash::Journal::execute`].
//! dupe never deletes a file and never overwrites one.

pub mod fingerprint;
pub mod folders;
pub mod matching;
pub mod model;
pub mod names;
pub mod plan;
pub mod probe;
pub mod rules;
pub mod scan;
pub mod session;
pub mod settings;
pub mod thumbs;
pub mod trash;
pub mod video;

pub use model::*;
