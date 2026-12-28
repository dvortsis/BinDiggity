//! Finds out what scrambled files are.
//!
//! Many posts have random subjects and filenames, so the crawl can't tell an NZB or an archive
//! among them. The first article of a file is enough for that: an NZB and an archive are known by
//! how they begin, and often they carry a title, or the names of what is in them.

mod checker;
pub(crate) mod contents;
pub(crate) mod names;

pub use checker::{CheckHold, CheckSettings, CheckStatus, CheckSummary, ContentChecker};
