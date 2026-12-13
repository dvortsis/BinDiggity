//! Frozen shared wire contracts, typed 64-bit IDs, error taxonomy, and `QueryAst` (semantic_version = 1).

pub mod dto;
pub mod error;
pub mod ids;
pub mod query;

pub use dto::*;
pub use error::*;
pub use ids::*;
pub use query::*;
