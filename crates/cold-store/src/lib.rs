pub mod cf;
pub mod codec;
pub mod config;
mod containment;
mod message_index;
mod path_checks;
mod store;

pub use config::{ColdStoreBudget, ColdStoreConfig};
pub use containment::verify_no_reparse_tree;
pub use message_index::MessageIndex;
pub use rocksdb::{IteratorMode, WriteBatch};
pub use store::{BlockCacheStats, CacheCounters, CheckpointTiming, ColdStore};

#[derive(Debug, thiserror::Error)]
pub enum ColdStoreError {
    #[error("unsafe cold-store path redirection: {0}")]
    UnsafePathRedirection(std::path::PathBuf),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    RocksDb(rocksdb::Error),
    #[error("cold store is read-only")]
    ReadOnly,
}

impl ColdStoreError {
    /// What is on the disk is damaged, so asking again doesn't help.
    pub fn is_corruption(&self) -> bool {
        matches!(self, Self::RocksDb(error) if error.kind() == rocksdb::ErrorKind::Corruption)
    }
}

impl From<rocksdb::Error> for ColdStoreError {
    fn from(error: rocksdb::Error) -> Self {
        if let Some((_, path)) = error.as_ref().split_once("BD_UNSAFE_PATH ") {
            Self::UnsafePathRedirection(path.into())
        } else {
            Self::RocksDb(error)
        }
    }
}

#[cfg(test)]
mod test_paths;
