pub mod containment;
pub mod interface;

pub use containment::{
    ContainedCatalogHandle, SqliteRuntimeInfo, open_contained_catalog, verify_sqlite_runtime,
};
pub use interface::*;
