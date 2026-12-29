//! BinDiggity core modular monolith engine.
//! Module boundaries follow §3.1 of USENET_BROWSER_MASTER_PLAN_v21.md.

pub mod accounts;
pub mod archives;
pub mod blocking;
pub mod catalog;
pub mod downloads;
pub mod duplicates;
pub mod grouping;
pub mod jobs;
pub mod media;
pub mod nntp;
pub mod nzb;
pub mod passwords;
pub mod policies;
pub mod presets;
pub mod qol;
pub mod query;
pub mod reconstruction;
pub mod repair;
pub mod retrieval;
mod settings;
pub mod storage;
pub mod unscramble;
pub mod watches;
