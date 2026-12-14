pub mod containment;
mod ingest;
pub mod interface;
mod read;
mod repository;
#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod tests;

pub use containment::{
    ContainedCatalogHandle, SqliteRuntimeInfo, open_contained_catalog, verify_sqlite_runtime,
};
pub use ingest::*;
pub use interface::*;
use read::content_type_name;
pub use repository::{CheckpointMetrics, CrawlCandidate, SqliteCatalog};
